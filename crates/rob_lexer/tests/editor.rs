//! The colors of the editors come from a grammar of their own, which must know all the keywords.

use serde_json::Value;

const GRAMMAR: &str = include_str!("../../../editors/vscode/syntaxes/rob.tmLanguage.json");

/// The words between `#[token("` and `")]`.
fn keywords() -> Vec<&'static str> {
    let parts = include_str!("../src/token.rs").split("#[token(\"").skip(1);
    parts
        .filter_map(|part| part.split('"').next())
        .filter(|word| word.starts_with(|c: char| c.is_ascii_alphabetic()))
        .collect()
}

#[test]
fn the_editor_grammar_has_all_the_keywords() {
    let grammar: Value = serde_json::from_str(GRAMMAR).unwrap();
    let repository = &grammar["repository"];
    let mut known = Vec::new();
    for group in ["keywords", "types"] {
        for pattern in repository[group]["patterns"].as_array().unwrap() {
            let words = pattern["match"].as_str().unwrap();
            known.extend(words.split(|c: char| !c.is_ascii_alphabetic()));
        }
    }
    // `\b` is glued to a word that is alone.
    let is_known = |word: &str| known.iter().any(|k| *k == word || *k == format!("b{word}"));
    let keywords = keywords();
    assert!(keywords.len() > 40);
    let missing: Vec<_> = keywords
        .into_iter()
        // `public` is only read to say that it is useless.
        .filter(|word| *word != "public" && !is_known(word))
        .collect();
    assert!(missing.is_empty(), "not in the grammar: {missing:?}");
}
