//! The Python-generated corpus (scripts/golden_ces.py): every canonical text must match byte for
//! byte, or an experiment dataset's digests would drift from what earlier experiments saved.

use golem_eval::canonical_json;
use serde_json::Value;

#[test]
fn canonical_text_matches_python_for_every_value() {
    let golden: Value = serde_json::from_str(include_str!("fixtures/canonical-golden.json"))
        .expect("canonical-golden.json is JSON");
    let cases = golden["canonical"].as_array().unwrap();
    assert!(cases.len() > 300);
    for case in cases {
        let value: Value = serde_json::from_str(case["input"].as_str().unwrap()).unwrap();
        assert_eq!(
            canonical_json::to_string(&value),
            case["canonical"].as_str().unwrap(),
            "input {}",
            case["input"]
        );
    }
}
