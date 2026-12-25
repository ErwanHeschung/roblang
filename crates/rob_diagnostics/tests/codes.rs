use std::collections::HashSet;

use rob_diagnostics::Code;

#[test]
fn codes_are_unique_and_documented() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/diagnostics.md");
    let doc = std::fs::read_to_string(path).unwrap();
    let mut seen = HashSet::new();
    for code in Code::ALL {
        assert!(
            seen.insert(code.as_str()),
            "{} is used twice",
            code.as_str()
        );
        let row = format!("| {} | {} |", code.as_str(), code.title());
        assert!(doc.contains(&row), "missing in docs/diagnostics.md: {row}");
    }
    let rows = doc.lines().filter(|line| line.starts_with("| E")).count();
    assert_eq!(rows, Code::ALL.len());
}
