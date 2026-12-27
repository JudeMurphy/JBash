#[path = "../vendor/brush-core/src/literal.rs"]
mod scan;

#[test]
fn scanner_matches_rust_at_every_byte_and_block_boundary() {
    for len in [0, 1, 31, 32, 33, 63, 64, 65, 97] {
        let mut data = vec![b'a'; len + 1];
        assert_eq!(scan::literal(&data[1..]), len != 0);
        for pos in 1..=len {
            for byte in 0..=255 {
                data[pos] = byte;
                assert_eq!(
                    scan::literal(&data[1..]),
                    scan::scalar(&data[1..]),
                    "len {len}, position {pos}, byte {byte}"
                );
            }
            data[pos] = b'a';
        }
    }
}

/// Each import costs the loader 50,000 instructions. A new one belongs into src/start.rs of
/// JUtils.
#[cfg(target_arch = "aarch64")]
#[test]
fn starts_with_few_imports() {
    let r = std::process::Command::new("/usr/bin/nm")
        .args(["-u", env!("CARGO_BIN_EXE_jbash")])
        .output()
        .unwrap();
    assert!(r.status.success());
    let known = [
        "__exit",
        "_dlopen",
        "_dlsym",
        "_mprotect",
        "_write",
        "dyld_stub_binder",
    ];
    let names = String::from_utf8(r.stdout).unwrap();
    let new: Vec<_> = names
        .split_whitespace()
        .filter(|n| !known.contains(n))
        .collect();
    assert!(
        new.is_empty(),
        "add these to src/start.rs of JUtils: {new:?}"
    );
}

#[test]
fn fuzz_parser_without_evaluating_input() {
    let shell: brush_core::Shell = Default::default();
    let alphabet = b"abcX 1_=+(){}[]\t\n'`$\\\"&;|<>!#*?%";
    let mut state = 0xdead_beef_u32;
    for len in (1..=96).cycle().take(10000) {
        let mut input = Vec::with_capacity(len);
        for _ in 0..len {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            input.push(alphabet[state as usize % alphabet.len()]);
        }
        let _ = shell.parse(&input[..]);
    }
}

#[test]
fn malformed_input_and_invalid_cli_are_diagnosed() {
    use std::process::Command;
    for args in [
        &["-c", "echo '"][..],
        &["-n", "-c", "if true; then"],
        &["-c"],
        &["--invalid"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_jbash"))
            .env_clear()
            .env("PATH", "/bin:/usr/bin")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty() && !output.stderr.is_empty());
    }
}

#[test]
fn standalone_printing_reports_broken_pipes() {
    for script in [
        r#"printf '%s\n' "$@""#,
        r#"printf "%s\n" "$@""#,
        "echo ready",
    ] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let result = std::process::Command::new(env!("CARGO_BIN_EXE_jbash"))
            .env_clear()
            .args(["-c", script, "test", "data"])
            .stdout(writer)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(141), "{script}");
        assert!(result.stderr.is_empty());
    }
}

#[test]
fn short_and_long_records_keep_their_suffix() {
    for len in [0, 1, 510, 511, 512, 513, 8192] {
        let value = "x".repeat(len);
        for (script, suffix) in [
            (r#"echo "$1""#, "\n"),
            (r#"printf "%s\n" "$@""#, "\n"),
            (r#"printf '%s\0' "$@""#, "\0"),
            (r#"printf "%s" "$1""#, ""),
        ] {
            let result = std::process::Command::new(env!("CARGO_BIN_EXE_jbash"))
                .env_clear()
                .args(["-c", script, "test", &value])
                .output()
                .unwrap();
            assert!(result.status.success() && result.stderr.is_empty());
            assert_eq!(result.stdout, format!("{value}{suffix}").as_bytes());
        }
    }
}
