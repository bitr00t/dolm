//! The command line end to end, with the mock engine and throwaway manifests.

use std::path::Path;

use assert_cmd::Command;
use predicates::prelude::*;

// SHA-256 of "abc".
const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

fn dolm(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("dolm").unwrap();
    cmd.current_dir(dir)
        .env_remove("DOLM_MANIFEST")
        .env_remove("DOLM_MODELS_DIR");
    cmd
}

fn manifest(dir: &Path, pin: &str) {
    std::fs::write(
        dir.join("models.toml"),
        format!(
            r#"
[[model]]
id = "tiny"
family = "translategemma"
file = "tiny.gguf"
quant = "F32"
params = "tiny"
license = "test"
source = "test"
provenance = "local-build"
{pin}
"#
        ),
    )
    .unwrap();
}

#[test]
fn translates_standard_input_with_the_mock_engine() {
    let dir = tempfile::tempdir().unwrap();
    dolm(dir.path())
        .args(["translate", "--model", "mock", "--from", "de", "--to", "en"])
        .write_stdin("hallo schöne welt")
        .assert()
        .success()
        .stdout("[de->en] HALLO SCHÖNE WELT\n");
}

#[test]
fn reads_a_file_and_drops_a_byte_order_mark() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("in.txt"), b"\xef\xbb\xbfguten morgen").unwrap();
    dolm(dir.path())
        .args([
            "translate",
            "-m",
            "mock",
            "--from",
            "de",
            "--to",
            "en",
            "-i",
            "in.txt",
        ])
        .assert()
        .success()
        .stdout("[de->en] GUTEN MORGEN\n");
}

#[test]
fn stats_go_to_standard_error_only() {
    let dir = tempfile::tempdir().unwrap();
    dolm(dir.path())
        .args([
            "translate",
            "-m",
            "mock",
            "--from",
            "en",
            "--to",
            "de",
            "--stats",
        ])
        .write_stdin("good morning")
        .assert()
        .success()
        .stdout("[en->de] GOOD MORNING\n")
        .stderr(predicate::str::contains("generated:        3 tokens"));
}

#[test]
fn paragraphs_go_through_one_by_one_and_protected_spans_survive() {
    let dir = tempfile::tempdir().unwrap();
    dolm(dir.path())
        .args(["translate", "-m", "mock", "--from", "de", "--to", "en"])
        .write_stdin("guten morgen\n\n  siehe https://example.com/a-b und <eos>\n")
        .assert()
        .success()
        .stdout("[de->en] GUTEN MORGEN\n\n  [de->en] SIEHE https://example.com/a-b UND <eos>\n");
}

#[test]
fn markdown_files_keep_their_markup() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("doc.md"),
        "# titel\n\n- erster punkt\n- `code` bleibt\n\n```\nnicht das\n```\n",
    )
    .unwrap();
    dolm(dir.path())
        .args([
            "translate",
            "-m",
            "mock",
            "--from",
            "de",
            "--to",
            "en",
            "-i",
            "doc.md",
        ])
        .assert()
        .success()
        .stdout(
            "# [de->en] TITEL\n\n- [de->en] ERSTER PUNKT\n- [de->en] `code` BLEIBT\n\n\
             ```\nnicht das\n```\n",
        );
}

#[test]
fn sentence_mode_shows_in_the_stats() {
    let dir = tempfile::tempdir().unwrap();
    dolm(dir.path())
        .args([
            "translate",
            "-m",
            "mock",
            "--from",
            "de",
            "--to",
            "en",
            "--stats",
            "--sentences",
        ])
        .write_stdin("Eins. Zwei.\n\nDrei.")
        .assert()
        .success()
        .stdout("[de->en] EINS. [de->en] ZWEI.\n\n[de->en] DREI.\n")
        .stderr(predicate::str::contains("units:            2 in 3 chunks"))
        .stderr(predicate::str::contains("warning").not());
}

#[test]
fn the_report_has_numbers_and_no_text() {
    let dir = tempfile::tempdir().unwrap();
    dolm(dir.path())
        .args([
            "translate",
            "-m",
            "mock",
            "--from",
            "de",
            "--to",
            "en",
            "--report",
            "report.json",
        ])
        .write_stdin("Geheimer Absatz eins.\n\nGeheimer Absatz zwei.")
        .assert()
        .success();
    let text = std::fs::read_to_string(dir.path().join("report.json")).unwrap();
    assert!(
        !text.contains("Geheim") && !text.contains("GEHEIM"),
        "{text}"
    );
    let report: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(report["units"], 2);
    assert_eq!(report["finish"], "done");
    assert_eq!(report["generated_tokens"], 8);
}

#[test]
fn refuses_same_language_and_empty_input() {
    let dir = tempfile::tempdir().unwrap();
    dolm(dir.path())
        .args(["translate", "-m", "mock", "--from", "de", "--to", "de"])
        .write_stdin("hallo")
        .assert()
        .failure()
        .stderr(predicate::str::contains("both de"));
    dolm(dir.path())
        .args(["translate", "-m", "mock", "--from", "de", "--to", "en"])
        .write_stdin("  \n")
        .assert()
        .failure()
        .stderr(predicate::str::contains("nothing to translate"));
}

#[test]
fn import_reports_the_pin_for_an_unpinned_model() {
    let dir = tempfile::tempdir().unwrap();
    manifest(dir.path(), "");
    std::fs::create_dir(dir.path().join("models")).unwrap();
    std::fs::write(dir.path().join("models/tiny.gguf"), b"abc").unwrap();

    dolm(dir.path())
        .args(["models", "import", "tiny"])
        .assert()
        .code(2)
        .stdout(predicate::str::contains(format!("sha256 = \"{ABC}\"")))
        .stdout(predicate::str::contains("size = 3"));
    dolm(dir.path())
        .args(["models", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("unpinned"));
}

#[test]
fn import_stamps_a_pinned_model_and_list_shows_it_ready() {
    let dir = tempfile::tempdir().unwrap();
    manifest(dir.path(), &format!("size = 3\nsha256 = \"{ABC}\""));
    std::fs::create_dir(dir.path().join("models")).unwrap();
    std::fs::write(dir.path().join("models/tiny.gguf"), b"abc").unwrap();

    dolm(dir.path())
        .args(["models", "list"])
        .assert()
        .stdout(predicate::str::contains("not imported"));
    dolm(dir.path())
        .args(["models", "import", "tiny"])
        .assert()
        .success()
        .stdout(predicate::str::contains("verified"));
    dolm(dir.path())
        .args(["models", "list"])
        .assert()
        .stdout(predicate::str::contains("ready"));
}

#[test]
fn import_refuses_a_tampered_file() {
    let dir = tempfile::tempdir().unwrap();
    manifest(dir.path(), &format!("size = 3\nsha256 = \"{ABC}\""));
    std::fs::create_dir(dir.path().join("models")).unwrap();
    std::fs::write(dir.path().join("models/tiny.gguf"), b"abd").unwrap();

    dolm(dir.path())
        .args(["models", "import", "tiny"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("hash mismatch"));
}

#[test]
fn translate_refuses_a_model_that_was_never_imported() {
    let dir = tempfile::tempdir().unwrap();
    manifest(dir.path(), &format!("size = 3\nsha256 = \"{ABC}\""));
    std::fs::create_dir(dir.path().join("models")).unwrap();
    std::fs::write(dir.path().join("models/tiny.gguf"), b"abc").unwrap();

    dolm(dir.path())
        .args(["translate", "-m", "tiny", "--from", "de", "--to", "en"])
        .write_stdin("hallo")
        .assert()
        .failure()
        .stderr(predicate::str::contains("isn't ready"));
}

#[test]
fn unknown_model_ids_list_the_known_ones() {
    let dir = tempfile::tempdir().unwrap();
    manifest(dir.path(), "");
    dolm(dir.path())
        .args(["models", "import", "nope"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("known ids: tiny"));
}

fn testset(dir: &Path) -> Vec<u8> {
    let bytes = concat!(
        "{\"id\":\"1\",\"source\":\"guten morgen\",\"reference\":\"good morning\"}\n",
        "{\"id\":\"2\",\"source\":\"  \"}\n",
        "{\"id\":\"3\",\"source\":\"bis morgen\"}\n",
    )
    .as_bytes()
    .to_vec();
    std::fs::write(dir.join("set.jsonl"), &bytes).unwrap();
    bytes
}

fn lines(path: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn bench(dir: &Path, extra: &[&str]) -> Command {
    let mut cmd = dolm(dir);
    cmd.args([
        "bench",
        "-m",
        "mock",
        "--from",
        "de",
        "--to",
        "en",
        "-i",
        "set.jsonl",
        "-o",
        "run",
    ])
    .args(extra);
    cmd
}

#[test]
fn bench_records_every_segment_and_the_totals() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = testset(dir.path());
    bench(dir.path(), &[]).assert().success();

    let hyps = lines(&dir.path().join("run/hypotheses.jsonl"));
    assert_eq!(hyps.len(), 3);
    assert_eq!(hyps[0]["hypothesis"], "[de->en] GUTEN MORGEN");
    assert_eq!(hyps[0]["finish"], "stop");
    // A bad segment is recorded, not fatal.
    assert_eq!(hyps[1]["finish"], "error");
    assert!(
        hyps[1]["error"]
            .as_str()
            .unwrap()
            .contains("nothing to translate")
    );

    let run: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("run/run.json")).unwrap())
            .unwrap();
    assert_eq!(run["model"]["id"], "mock");
    assert_eq!(run["pair"], "de-en");
    assert_eq!(
        run["testset"]["sha256"],
        dolm_models::verify::sha256_hex(&bytes)
    );
    assert_eq!(run["totals"]["segments"], 3);
    assert_eq!(run["totals"]["errors"], 1);
    assert_eq!(run["totals"]["generated_tokens"], 6);
}

#[test]
fn bench_runs_documents_through_the_pipeline() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("docs.jsonl"),
        concat!(
            "{\"id\":\"a1\",\"document\":\"a\",\"source\":\"eins zwei\"}\n",
            "{\"id\":\"a2\",\"document\":\"a\",\"source\":\"drei\"}\n",
            "{\"id\":\"b1\",\"document\":\"b\",\"source\":\"42\"}\n",
            "{\"id\":\"b2\",\"document\":\"b\",\"source\":\" \"}\n",
        ),
    )
    .unwrap();
    dolm(dir.path())
        .args([
            "bench",
            "-m",
            "mock",
            "--from",
            "de",
            "--to",
            "en",
            "-i",
            "docs.jsonl",
            "-o",
            "run",
            "--documents",
            "--sentences",
        ])
        .assert()
        .success()
        .stderr(predicate::str::contains("[   2/2]"));
    let hyps = lines(&dir.path().join("run/hypotheses.jsonl"));
    let texts: Vec<&str> = hyps
        .iter()
        .map(|h| h["hypothesis"].as_str().unwrap())
        .collect();
    assert_eq!(texts, ["[de->en] EINS ZWEI", "[de->en] DREI", "42", ""]);
    assert_eq!(hyps[0]["chunks"], 1);
    assert_eq!(hyps[3]["finish"], "error");
    let run: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("run/run.json")).unwrap())
            .unwrap();
    assert_eq!(run["config"]["pipeline"]["chunking"], "sentences");
    assert_eq!(run["config"]["pipeline"]["placeholders"], "double-bracket");
}

#[test]
fn bench_resumes_but_never_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    testset(dir.path());
    bench(dir.path(), &["--limit", "1"]).assert().success();
    assert_eq!(lines(&dir.path().join("run/hypotheses.jsonl")).len(), 1);

    bench(dir.path(), &[])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--resume"));
    bench(dir.path(), &["--resume"])
        .assert()
        .success()
        .stderr(predicate::str::contains("3 segments, 1 already done"));

    let ids: Vec<String> = lines(&dir.path().join("run/hypotheses.jsonl"))
        .iter()
        .map(|h| h["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(ids, ["1", "2", "3"]);
}

/// The whole path with a real GGUF file: pin, import, translate. Needs
/// `DOLM_TINY_MODEL`, like the engine tests.
#[cfg(feature = "llama")]
#[test]
fn pins_imports_and_runs_the_tiny_model() {
    let Some(tiny) = std::env::var_os("DOLM_TINY_MODEL") else {
        eprintln!("DOLM_TINY_MODEL isn't set, skipping");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("models")).unwrap();
    std::fs::copy(&tiny, dir.path().join("models/tiny.gguf")).unwrap();
    manifest(dir.path(), "");

    let out = dolm(dir.path())
        .args(["models", "import", "tiny"])
        .assert()
        .code(2)
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8(out).unwrap();
    let pin_start = out.find("size = ").unwrap();
    manifest(dir.path(), &out[pin_start..]);

    dolm(dir.path())
        .args(["models", "import", "tiny"])
        .assert()
        .success();
    dolm(dir.path())
        .args(["models", "inspect", "tiny"])
        .assert()
        .success()
        .stdout(predicate::str::contains("architecture:    llama"));
    dolm(dir.path())
        .args([
            "translate",
            "-m",
            "tiny",
            "--from",
            "en",
            "--to",
            "de",
            "--gpu-layers",
            "0",
            "--stats",
        ])
        .write_stdin("Hello world.")
        .assert()
        .success()
        .stderr(predicate::str::contains("gpu layers:       0/2"));

    testset(dir.path());
    dolm(dir.path())
        .args([
            "bench",
            "-m",
            "tiny",
            "--from",
            "de",
            "--to",
            "en",
            "-i",
            "set.jsonl",
            "-o",
            "run",
            "--gpu-layers",
            "0",
            "--max-tokens",
            "4",
        ])
        .assert()
        .success();
    let run: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("run/run.json")).unwrap())
            .unwrap();
    let pinned = out[pin_start..].split('"').nth(1).unwrap();
    assert_eq!(run["model"]["sha256"], pinned);
    assert_eq!(run["llama_cpp"], dolm_engine::LLAMA_CPP_BUILD);
    assert_eq!(run["load"]["layers"], 2);
    assert_eq!(run["totals"]["segments"], 3);
}

const GLOSSARY: &str =
    "de;en;note\n# house style\nMieter;tenant\nKaution;security deposit;not just deposit\n";

#[test]
fn glossary_terms_get_checked_and_pinned() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("terms.csv"), GLOSSARY).unwrap();
    let args = [
        "translate",
        "-m",
        "mock",
        "--from",
        "de",
        "--to",
        "en",
        "--glossary",
        "terms.csv",
    ];
    let text = "der mieter zahlt.\n\ndie kaution auch.\n";
    // The mock can't take terms, so both paragraphs miss theirs. The
    // warnings point into the glossary without quoting it.
    dolm(dir.path())
        .args(args)
        .arg("--stats")
        .write_stdin(text)
        .assert()
        .success()
        .stdout("[de->en] DER MIETER ZAHLT.\n\n[de->en] DIE KAUTION AUCH.\n")
        .stderr(predicate::str::contains(
            "glossary:         2 entries, checked only",
        ))
        .stderr(predicate::str::contains(
            "warning: line 1: the glossary term from line 3 of the glossary is missing",
        ))
        .stderr(predicate::str::contains(
            "warning: line 3: the glossary term from line 4 of the glossary is missing",
        ))
        .stderr(predicate::str::contains("tenant").not());
    // Pinned, the terms come back whatever the model does.
    dolm(dir.path())
        .args(args)
        .args(["--pin-missed", "--stats"])
        .write_stdin(text)
        .assert()
        .success()
        .stdout("[de->en] DER tenant ZAHLT.\n\n[de->en] DIE security deposit AUCH.\n")
        .stderr(predicate::str::contains("pinned:           2 units"))
        .stderr(predicate::str::contains("warning").not());
}

#[test]
fn pinning_needs_a_glossary() {
    let dir = tempfile::tempdir().unwrap();
    dolm(dir.path())
        .args([
            "translate",
            "-m",
            "mock",
            "--from",
            "de",
            "--to",
            "en",
            "--pin-missed",
        ])
        .write_stdin("hallo")
        .assert()
        .failure()
        .stderr(predicate::str::contains("--glossary"));
}

#[test]
fn glossary_check_counts_without_printing_terms() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("terms.csv"),
        "de,en\nMieter|Mieterin,tenant\nKaution,\n",
    )
    .unwrap();
    dolm(dir.path())
        .args(["glossary", "check", "terms.csv"])
        .assert()
        .success()
        .stdout(predicate::str::contains("entries:  1"))
        .stdout(predicate::str::contains("skipped:  1"))
        .stdout(predicate::str::contains(
            "de:       2 terms, 1 entries with more than one",
        ))
        .stdout(predicate::str::contains("Mieter").not());
    std::fs::write(dir.path().join("bad.csv"), "source,target\nMiete,rent\n").unwrap();
    dolm(dir.path())
        .args(["glossary", "check", "bad.csv"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("named `de` and `en`"));
}

#[test]
fn bench_records_the_glossary_and_its_flags() {
    let dir = tempfile::tempdir().unwrap();
    testset(dir.path());
    std::fs::write(dir.path().join("terms.csv"), "de,en\nmorgen,tomorrow\n").unwrap();
    bench(dir.path(), &["--pipeline", "--glossary", "terms.csv"])
        .assert()
        .success();
    let hyps = lines(&dir.path().join("run/hypotheses.jsonl"));
    assert_eq!(hyps[0]["flags"], serde_json::json!(["term-missing"]));
    assert_eq!(hyps[0]["pinned"], 0);
    let run: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("run/run.json")).unwrap())
            .unwrap();
    let pipeline = &run["config"]["pipeline"];
    assert_eq!(pipeline["glossary"]["entries"], 1);
    assert_eq!(pipeline["glossary"]["in_prompt"], false);
    assert_eq!(pipeline["glossary"]["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(pipeline["pin_missed"], false);

    std::fs::remove_dir_all(dir.path().join("run")).unwrap();
    bench(
        dir.path(),
        &["--pipeline", "--glossary", "terms.csv", "--pin-missed"],
    )
    .assert()
    .success();
    let hyps = lines(&dir.path().join("run/hypotheses.jsonl"));
    assert_eq!(hyps[0]["hypothesis"], "[de->en] GUTEN tomorrow");
    assert_eq!(hyps[0]["pinned"], 1);
    assert!(hyps[0].get("flags").is_none(), "no flags left");
}
