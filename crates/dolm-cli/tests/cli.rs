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
            "--max-tokens",
            "8",
            "--stats",
        ])
        .write_stdin("Hello world.")
        .assert()
        .success()
        .stderr(predicate::str::contains("gpu layers:       0/2"));
}
