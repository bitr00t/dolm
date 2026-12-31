//! The lab's protection sets against the scanners.
//!
//! Every string a segment's `keep` list names must sit inside a protected
//! span, so the model never sees it. The lab then measures whether the
//! placeholders standing in for them survive.

use std::path::Path;

use dolm_segment::mask::{Style, protected_spans};

fn rows(name: &str) -> Vec<serde_json::Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../lab/testsets")
        .join(format!("{name}.jsonl"));
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn every_kept_string_is_protected() {
    for name in ["protect-en-de", "protect-de-en"] {
        let rows = rows(name);
        assert_eq!(rows.len(), 24, "{name}");
        for row in rows {
            let id = row["id"].as_str().unwrap();
            let source = row["source"].as_str().unwrap();
            let spans = protected_spans(source);
            for keep in row["keep"].as_array().unwrap() {
                let keep = keep.as_str().unwrap();
                for (at, _) in source.match_indices(keep) {
                    let end = at + keep.len();
                    assert!(
                        spans
                            .iter()
                            .any(|s| s.range.start <= at && end <= s.range.end),
                        "{name} {id}: {keep:?} isn't protected"
                    );
                }
            }
            // And masking leaves none of them for the model to see. Strings
            // that look like placeholders themselves are skipped: the masked
            // text is full of those by design.
            let masked = dolm_segment::mask::Masked::new(source, &spans, Style::DoubleBracket);
            for keep in row["keep"].as_array().unwrap() {
                let keep = keep.as_str().unwrap();
                let look_alike = ["{", "[[", "⟦", "<x"].iter().any(|p| keep.starts_with(p));
                assert!(
                    look_alike || !masked.text().contains(keep),
                    "{name} {id}: {keep:?} still visible"
                );
            }
        }
    }
}
