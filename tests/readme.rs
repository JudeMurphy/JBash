// The old six-column comparison scrolled off the phone screen.
#[test]
fn phone_tables_cover_five_tasks_per_shell() {
    let mut counts = std::collections::BTreeMap::new();
    for row in include_str!("../README.md")
        .lines()
        .filter(|s| s.starts_with("| "))
    {
        let mut cells = row.trim_matches('|').split('|').map(str::trim);
        let shell = cells.next().unwrap().trim_matches('*');
        assert!(cells.clone().count() <= 3 && !row.contains("]("), "{row}");
        if shell == "Shell" {
            continue;
        }
        for cell in cells {
            let suffix = if shell == "JBash" { " ms" } else { "×" };
            if shell == "JBash" || cell != "tie" {
                let value = cell.trim_matches('*').strip_suffix(suffix).expect(row);
                assert!(value.parse::<f64>().is_ok(), "{row}");
            }
            *counts.entry(shell).or_insert(0) += 1;
        }
    }
    assert_eq!(counts.len(), 9);
    assert!(counts.values().all(|&n| n == 5));
}
