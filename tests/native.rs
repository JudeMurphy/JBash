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
fn standalone_printf_reports_broken_pipes() {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_jbash"))
        .env_clear()
        .args(["-c", "printf '%s\\n' \"$@\"", "test", "data"])
        .stdout(writer)
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(141));
    assert!(result.stderr.is_empty());
}
