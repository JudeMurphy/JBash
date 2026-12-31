// GitHub's phone view is 324 px wide: four short columns, and one number per cell for each shell.
#[test]
fn phone_tables_compare_every_rival() {
    let mut rows = 0;
    let mut ours = 0.0;
    let (mut before, mut shells) = ("", false);
    for line in include_str!("../bench/results.md").lines() {
        let first = !before.starts_with('|');
        before = line;
        if !line.starts_with("| ") {
            continue;
        }
        let plain = line.replace("\\|", "/");
        let cells: Vec<_> = plain
            .trim_matches('|')
            .split('|')
            .map(|s| s.trim().trim_matches('*'))
            .collect();
        assert!(cells.len() == 4 && !line.contains("]("), "{line}");
        if first {
            shells = cells[0] == "Shell";
            assert!(!shells || cells[1..] == ["Time (ms)", "Speed (per s)", "vs JBash"]);
        }
        // The others compare builds and numbers of shells.
        if first || !shells {
            continue;
        }
        let number = |s: &str| s.replace(',', "").parse::<f64>().expect(line);
        let time = number(cells[1]);
        // The speed is the same measurement, rounded for reading.
        assert!(
            (number(cells[2]) * time / 1000.0 - 1.0).abs() < 0.08,
            "{line}"
        );
        if cells[0] == "JBash" {
            ours = time;
            assert!(
                ["Fastest", "Tied", "Not first"].contains(&cells[3]),
                "{line}"
            );
        } else if let Some(ratio) = cells[3].strip_suffix("× slower") {
            assert!(number(ratio) >= 1.0 && time >= ours, "{line}");
        } else if let Some(ratio) = cells[3].strip_suffix("× faster") {
            assert!(number(ratio) >= 1.0 && time <= ours, "{line}");
        } else {
            assert_eq!(cells[3], "tie", "{line}");
        }
        rows += 1;
    }
    assert_eq!(rows, 5 * 9);
    // The language table now puts all three script medians on one row per shell.
    let data: serde_json::Value =
        serde_json::from_str(include_str!("../bench/language-results.json")).unwrap();
    let (_, table) = include_str!("../bench/results.md")
        .split_once("|Shell|20,000 loop rounds|5,000 function calls|Read 5,000 lines|\n")
        .unwrap();
    let mut lines = table.lines().skip(1);
    for (label, key) in [
        ("JBash", "JBash"),
        ("macOS Ksh", "ksh"),
        ("Ksh 93u+m 1.0.10", "extra-ksh"),
        ("Nushell", "nu"),
        ("Dash 0.5.13.6", "extra-dash"),
        ("macOS Dash", "dash"),
        ("macOS Zsh", "zsh"),
        ("Zsh 5.9.3", "extra-zsh"),
        ("macOS Bash", "bash"),
        ("Bash 5.3.20", "bash5"),
        ("Brush", "brush"),
        ("Fish", "fish"),
    ] {
        let line = lines.next().unwrap();
        let mut cells = line
            .trim_matches('|')
            .split('|')
            .map(|s| s.trim_matches('*'));
        assert_eq!(cells.next(), Some(label));
        for task in ["loop", "calls", "lines"] {
            let rounds = data["tasks"][task]["rounds_us"].as_array().unwrap();
            assert_eq!(rounds.len(), 31);
            let mut times: Vec<_> = rounds.iter().map(|r| r[key][0].as_u64().unwrap()).collect();
            times.sort_unstable();
            let ms: f64 = cells.next().unwrap().parse().expect(line);
            assert!(
                (ms * 1000.0 - times[15] as f64).abs() <= 5.0,
                "{label} {task}"
            );
        }
        assert!(cells.next().is_none());
    }
    assert_eq!(lines.next(), Some(""));
}

#[test]
fn readme_reports_all_93_wins_and_the_gnu_bash_medians() {
    let data: serde_json::Value =
        serde_json::from_str(include_str!("../bench/language-results.json")).unwrap();
    let readme = include_str!("../README.md");
    assert!(readme.contains("93 of 93"));
    for task in ["loop", "calls", "lines"] {
        let rounds = data["tasks"][task]["rounds_us"].as_array().unwrap();
        assert_eq!(rounds.len(), 31);
        for round in rounds {
            let times = round.as_object().unwrap();
            assert_eq!(times.len(), 12);
            let ours = times["JBash"][0].as_u64().unwrap();
            assert!(
                times
                    .iter()
                    .all(|(name, t)| name == "JBash" || ours < t[0].as_u64().unwrap())
            );
        }
        let median = |key: &str| {
            let mut values: Vec<_> = rounds.iter().map(|r| r[key][0].as_u64().unwrap()).collect();
            *values.select_nth_unstable(15).1 as f64
        };
        let ours = median("JBash");
        let ms = ours / 1000.0;
        let ratio = median("bash5") / ours;
        assert!(readme.contains(&format!("| {ms:.2} ms | **{ratio:.1}×** |")));
    }
}
