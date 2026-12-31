//! The prompt builders against the models' own chat templates.
//!
//! `lab/render_prompts.py` renders every case in `fixtures/prompts/cases.json`
//! through the upstream template and writes one `.txt` per case. This test
//! builds the same prompts in Rust and compares them byte for byte. A mismatch
//! means the hand-written format drifted from the template, or the template
//! changed upstream. Either way, regenerate the fixtures and read the diff
//! before touching the code.

use std::path::Path;

use dolm_core::{LangPair, SecretText};
use dolm_models::Family;
use serde::Deserialize;

#[derive(Deserialize)]
struct Cases {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    family: Family,
    source: String,
    target: String,
    text: String,
    /// Text before the one to translate, for families that take it.
    #[serde(default)]
    context: Option<String>,
}

#[test]
fn prompts_match_the_upstream_templates() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/prompts");
    let cases: Cases =
        serde_json::from_str(&std::fs::read_to_string(dir.join("cases.json")).unwrap()).unwrap();
    assert!(!cases.cases.is_empty());

    for case in cases.cases {
        let pair =
            LangPair::new(case.source.parse().unwrap(), case.target.parse().unwrap()).unwrap();
        let expected = std::fs::read_to_string(dir.join(format!("{}.txt", case.name)))
            .unwrap_or_else(|e| panic!("{}: missing fixture ({e})", case.name));
        let context = case.context.map(SecretText::new);
        let prompt = case
            .family
            .prompt_with_context(pair, &SecretText::new(case.text), context.as_ref())
            .unwrap();
        let rendered = prompt.render();
        assert_eq!(
            rendered.expose(),
            expected,
            "{}: the prompt differs from the template's rendering",
            case.name
        );
    }
}
