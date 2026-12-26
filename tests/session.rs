mod support;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Output};
use support::{TempDir, run, shell};
use tokio::process::Command;

fn session(home: &Path) -> Command {
    let mut cmd = shell(&support::jbash(env!("CARGO_BIN_EXE_jbash")), home);
    cmd.arg("--session");
    cmd
}

fn rows(output: Output, code: i32) -> Vec<Value> {
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[tokio::test]
async fn shell_state_status_pipes_traps_and_stdin() {
    let home = TempDir::new().unwrap();
    fs::create_dir(home.path().join("src")).unwrap();
    let scripts = [
        "cd src && export V='two words'; f() { printf '<%s>' \"$V\"; }; trap 'echo ending' EXIT; set -o pipefail; false | true",
        "echo \"$?\"; f; /bin/cat; /bin/cat /dev/stdin; pwd; echo error >&2",
        "exit 7",
    ];
    let mut input = String::new();
    for (id, script) in scripts.iter().enumerate() {
        input.push_str(&format!("{}\n", json!({"id":id,"script":script})));
    }
    input.push_str("{\"id\":5,\"script\":\"echo bad\"}\n");
    let values = rows(run(&mut session(home.path()), &input).await.unwrap(), 7);
    assert_eq!(values.len(), 3);
    assert_eq!(values[0]["status"], 1);
    assert_eq!(values[0]["pipeline"], json!([1, 0]));
    assert_eq!(values[1]["cwd"], json!(home.path().join("src")));
    assert_eq!(values[1]["stderr"], "error\n");
    assert_eq!(values[2]["exit"], true);
    assert_eq!(values[2]["status"], 7);
    let ordinary = run(
        shell(Path::new("/bin/bash"), home.path())
            .arg("-c")
            .arg(scripts.join("\n")),
        "",
    )
    .await
    .unwrap();
    assert_eq!(ordinary.status.code(), Some(7));
    for (field, expected) in [("stdout", ordinary.stdout), ("stderr", ordinary.stderr)] {
        let all: String = values.iter().map(|r| r[field].as_str().unwrap()).collect();
        assert_eq!(all.as_bytes(), expected);
    }
}

#[tokio::test]
async fn empty_and_comment_frames_preserve_previous_shell_status() {
    let home = TempDir::new().unwrap();
    let input = r##"{"id":1,"script":"false"}
{"id":2,"script":"# comment"}
{"id":3,"script":""}
{"id":4,"script":"  \t\n# another comment\n\n"}
{"id":5,"script":"echo \"$?\""}
{"id":6,"script":"false"}
{"id":7,"script":""}
"##;
    let data = rows(run(&mut session(home.path()), input).await.unwrap(), 1);
    assert_eq!(data.len(), 7);
    for row in &data[..4] {
        assert_eq!(row["status"], 1);
        assert_eq!(row["pipeline"], json!([1]));
    }
    assert_eq!(data[4]["stdout"], "1\n");
    assert_eq!(data[4]["status"], 0);
    assert_eq!(data[6]["status"], 1);
}

#[tokio::test]
async fn independent_steps_overlap_and_require_success() {
    let home = TempDir::new().unwrap();
    let input = r#"{"id":0,"script":"export V=ok; false"}
{"id":1,"plan":[{"argv":["/usr/bin/mkfifo","sync"]},{"argv":["/bin/cat","sync"],"after":[0]},{"argv":["/bin/sh","-c","echo \"$V\" >sync"],"after":[0]},{"argv":["/bin/echo","$(false)"],"after":[1,2]},{"argv":["/usr/bin/false"]},{"argv":["/usr/bin/touch","bad"],"after":[4]},{"argv":["/usr/bin/true"],"after":[5]},{"argv":["/missing-jbash-test"]}]}
{"id":2,"script":"echo $?"}
"#;
    let data = rows(
        run(session(home.path()).args(["--jobs", "2"]), input)
            .await
            .unwrap(),
        0,
    );
    assert_eq!(data[1]["status"], 1);
    let r = &data[1]["results"];
    assert_eq!(r[1]["stdout"], "ok\n");
    assert_eq!(r[3]["stdout"], "$(false)\n");
    assert_eq!(r[5], json!({"status":null,"blocked_by":4}));
    assert_eq!(r[6]["blocked_by"], 5);
    assert_eq!(r[7]["status"], 127);
    assert_eq!(data[2]["stdout"], "1\n");
    assert!(!home.path().join("bad").exists());
}

#[tokio::test]
async fn reject_before_side_effects_resync_and_isolate_protocol() {
    let home = TempDir::new().unwrap();
    let input = "x".repeat(66000)
        + r#"
{"id":1,"script":"touch bad","plan":null}
{"id":2,"script":"touch bad","script":"touch bad"}
{"id":3,"script":"touch bad","other":2}
{"id":4,"plan":[{"argv":["/usr/bin/touch","bad"]},{"argv":["relative"]}]}
{"id":5,"plan":[{"argv":["/usr/bin/touch","bad"],"after":[0]}]}
{"id":6,"reads":[["head","x"]]}
{"id":7,"script":"exec /usr/bin/touch bad"}
{"id":8,"script":"echo ok"}
{"id":9,"script":"touch bad"}"#;
    let data = rows(run(&mut session(home.path()), &input).await.unwrap(), 0);
    assert_eq!(data.len(), 10);
    for (i, row) in data.iter().enumerate() {
        if i == 8 {
            assert_eq!(row["stdout"], "ok\n");
        } else {
            assert_eq!(row["status"], 2, "{row}");
        }
    }
    assert!(!home.path().join("bad").exists());
}

#[tokio::test]
async fn positional_or_malformed_frames_never_execute() {
    let home = TempDir::new().unwrap();
    let input = r#"[1,"touch bad"]
{"id":2,"plan":[{"argv":["/usr/bin/touch","bad"]},[["/bin/echo","bad"]]]}
{"id":3,"plan":[{"argv":["/bin/echo","bad"],"argv":["/usr/bin/touch","bad"]}]}
{"id":4,"script":"touch bad"} trailing
{"id":5,"script":"touch bad"
{"id":6,"script":"touch bad\u0000"}
{"id":7,"script":"printf ok"}
"#;
    let data = rows(run(&mut session(home.path()), input).await.unwrap(), 0);
    assert_eq!(data.len(), 7);
    for row in &data[..6] {
        assert_eq!(row["status"], 2, "{row}");
    }
    assert_eq!(data[6]["stdout"], "ok");
    assert!(!home.path().join("bad").exists());
}

#[tokio::test]
async fn frame_limits_reject_bytes_and_recover_without_losing_status() {
    use tokio::io::AsyncWriteExt;
    let home = TempDir::new().unwrap();
    let mut input = Vec::new();
    for (width, script) in [
        (65536, "false"),
        (65537, "touch bad"),
        (131072, "touch bad"),
    ] {
        let start = input.len();
        serde_json::to_writer(&mut input, &json!({"id":width, "script":script})).unwrap();
        input.resize(start + width - 1, b' ');
        input.push(b'\n');
    }
    input.extend_from_slice(b"{\"id\":4,\"script\":\"touch bad #\xff\"}\n");
    input.extend_from_slice(b"{\"id\":5,\"script\":\"echo $?\"}\n");
    input.extend_from_slice(b"{\"id\":6,\"script\":\"touch bad\"}");
    let mut child = session(home.path()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(&input).await.unwrap();
    let data = rows(support::finish(child, 5).await.unwrap(), 0);
    assert_eq!(data.len(), 6);
    assert_eq!(data[0]["status"], 1);
    for i in [1, 2, 3, 5] {
        assert_eq!(data[i]["status"], 2);
        assert_eq!(data[i]["id"], Value::Null);
    }
    assert_eq!(data[4]["stdout"], "1\n");
    assert!(!home.path().join("bad").exists());
}

#[tokio::test]
async fn explicit_closures_match_bash_for_external_commands() {
    let home = TempDir::new().unwrap();
    fs::write(home.path().join("README.md"), "line\n").unwrap();
    let jbash = support::jbash(env!("CARGO_BIN_EXE_jbash"));
    for script in [
        "/usr/bin/head -n1 README.md >&-",
        "/usr/bin/head -n1 <&-",
        "/usr/bin/head missing 2>&-",
        "/usr/bin/head -n1 README.md 2>&1 >&-",
        "/usr/bin/head -n1 README.md >&- 2>&-",
        "/usr/bin/head -n1 README.md 3>&1 >&- >&3",
    ] {
        let expected = run(
            shell(Path::new("/bin/bash"), home.path()).args(["-c", script]),
            "",
        )
        .await
        .unwrap();
        let actual = run(shell(&jbash, home.path()).args(["-c", script]), "")
            .await
            .unwrap();
        assert_eq!(actual, expected, "{script}");
        let request = format!("{}\n", json!({"id":1,"script":script}));
        let status = expected.status.code().unwrap();
        let data = rows(
            run(&mut session(home.path()), &request).await.unwrap(),
            status,
        );
        assert_eq!(data[0]["status"], status, "{script}");
        for (field, bytes) in [("stdout", expected.stdout), ("stderr", expected.stderr)] {
            assert_eq!(
                data[0][field].as_str().unwrap().as_bytes(),
                bytes,
                "{script}"
            );
        }
    }
}

#[tokio::test]
async fn concurrent_streams_stay_ordered_under_descriptor_pressure() {
    use nix::sys::resource::{Resource, setrlimit};
    use tokio::io::AsyncWriteExt;
    let home = TempDir::new().unwrap();
    let payload = "Xλ".repeat(6147);
    fs::write(home.path().join("fixture"), &payload).unwrap();
    let agents = std::env::var("JBASH_STRESS_AGENTS")
        .map(|s| s.parse::<usize>().unwrap().clamp(30, 100))
        .unwrap_or(30);
    let payload = &payload;
    let dir = home.path();
    let sessions = (0..agents).map(|id| async move {
        let mut cmd = session(dir);
        // SAFETY: only the test child receives this reduced limit before exec.
        unsafe {
            cmd.pre_exec(|| setrlimit(Resource::RLIMIT_NOFILE, 64, 64).map_err(Into::into));
        }
        let mut child = cmd.spawn().unwrap();
        let mut request = String::new();
        for n in 0..20 {
            let script = format!(
                "printf O{id}.{n}; printf E{id}.{n} >&2; /bin/cat fixture; \
                 printf M; /bin/cat fixture >&2; printf Z; printf X >&2"
            );
            request.push_str(&format!("{}\n", json!({"id":n,"script":script})));
        }
        let mut input = child.stdin.take().unwrap();
        input.write_all(request.as_bytes()).await.unwrap();
        drop(input);
        let output = support::finish(child, 30).await.unwrap();
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        let mut lines = output.stdout.split(|b| *b == b'\n');
        for n in 0..20 {
            let row: Value = serde_json::from_slice(lines.next().unwrap()).unwrap();
            assert_eq!(row["id"], n);
            assert_eq!(row["status"], 0);
            assert!(
                row["stdout"] == format!("O{id}.{n}{payload}MZ"),
                "stdout mismatch in agent {id}, request {n}"
            );
            assert!(
                row["stderr"] == format!("E{id}.{n}{payload}X"),
                "stderr mismatch in agent {id}, request {n}"
            );
        }
        assert!(lines.next().unwrap().is_empty());
        assert!(lines.next().is_none());
    });
    futures::future::join_all(sessions).await;
}

#[tokio::test]
async fn exact_ids_are_checked_before_any_effect() {
    let home = TempDir::new().unwrap();
    let input = r#"{"id":18446744073709551616,"script":"touch bad"}
{"id":-9223372036854775809,"plan":[{"argv":["/usr/bin/touch","bad"]}]}
{"id":1.5,"script":"touch bad"}
{"id":1e3,"script":"touch bad"}
{"id":18446744073709551615,"script":"true"}
{"id":-9223372036854775808,"script":"true"}
{"id":"18446744073709551616","script":"true"}
"#;
    let data = rows(run(&mut session(home.path()), input).await.unwrap(), 0);
    assert_eq!(data.len(), 7);
    for row in &data[..4] {
        assert_eq!(row["status"], 2);
        assert_eq!(row["id"], Value::Null);
    }
    assert_eq!(data[4]["id"], u64::MAX);
    assert_eq!(data[5]["id"], i64::MIN);
    assert_eq!(data[6]["id"], "18446744073709551616");
    assert!(!home.path().join("bad").exists());
}

#[tokio::test]
async fn drains_large_output_and_preserves_binary_diagnostics() {
    let home = TempDir::new().unwrap();
    let input = r#"{"id":1,"script":"/usr/bin/head -c 300000 /dev/zero; echo 'src/main.rs:13:42: error' >&2"}
{"id":2,"script":"printf '\\377'; trap 'echo done' EXIT"}
"#;
    let data = rows(run(&mut session(home.path()), input).await.unwrap(), 0);
    assert_eq!(data[0]["stdout_bytes"], 300000);
    assert_eq!(data[0]["stdout_truncated"], true);
    assert_eq!(data[0]["stdout"].as_str().unwrap().len(), 128 << 10);
    assert_eq!(
        data[0]["diagnostics"][0],
        json!({"file":"src/main.rs","line":13,"column":42,"message":"error"})
    );
    assert_eq!(data[1]["stdout_base64"], "/w==");
    assert_eq!(data[2]["stdout"], "done\n");
    assert_eq!(data[2]["id"], Value::Null);
}

#[tokio::test]
async fn buffered_builtin_output_stays_ordered_across_external_commands() {
    let home = TempDir::new().unwrap();
    fs::write(home.path().join("fixture"), "one\ntwo\n").unwrap();
    let input =
        r#"{"id":1,"script":"printf before; /bin/echo middle; printf after; /bin/echo err >&2"}
{"id":2,"script":"cat fixture | wc -l"}
"#
        .repeat(32);
    let data = rows(
        run(session(home.path()).arg("--fuse"), &input)
            .await
            .unwrap(),
        0,
    );
    assert_eq!(data.len(), 64);
    for pair in data.as_chunks::<2>().0 {
        assert_eq!(pair[0]["stdout"], "beforemiddle\nafter");
        assert_eq!(pair[0]["stderr"], "err\n");
        assert_eq!(pair[1]["stdout"].as_str().unwrap().trim(), "2");
        assert_eq!(pair[1]["pipeline"], json!([0, 0]));
    }
}

#[tokio::test]
async fn syntax_errors_report_source_and_exit() {
    let home = TempDir::new().unwrap();
    let data = rows(
        run(
            &mut session(home.path()),
            "{\"id\":\"bad\",\"script\":\"if ; then fi\"}\n",
        )
        .await
        .unwrap(),
        2,
    );
    assert_eq!(data[0]["diagnostics"][0]["line"], 1);
    assert_eq!(data[0]["exit"], true);
}

#[tokio::test]
async fn startup_rejects_untrusted_options() {
    let home = TempDir::new().unwrap();
    for pair in [
        ["--jobs", "5"],
        ["--jcore", "lib.dylib"],
        ["-c", "touch bad"],
    ] {
        let output = run(session(home.path()).args(pair), "").await.unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
    }
    let output = run(session(home.path()).env("BASH_ENV", "init.sh"), "")
        .await
        .unwrap();
    assert!(!output.status.success());
    assert!(!home.path().join("bad").exists());
}

#[tokio::test]
#[ignore = "set JCORE to an absolute path to a trusted JUtils libjcore.dylib"]
async fn jcore_native_reads_follow_edits_and_enforce_root() {
    let home = TempDir::new().unwrap();
    fs::write(home.path().join("file"), "first\n").unwrap();
    fs::create_dir(home.path().join("src")).unwrap();
    fs::write(home.path().join("src/lib.rs"), "fn example() {}\n").unwrap();
    fs::create_dir(home.path().join("src/tests")).unwrap();
    fs::write(
        home.path().join("src/tests/check.rs"),
        "#[test] fn smoke() { example(); }\n",
    )
    .unwrap();
    let input = r#"{"id":0,"reads":[["head","-n","1","file"]]}
{"id":1,"script":"echo changed >file; cd src"}
{"id":2,"reads":[["head","-n","1","file"]]}
{"id":3,"script":"cd .."}
{"id":4,"reads":[["head","-n","1","file"]]}
{"id":5,"reads":[["understand","src","example"]]}
"#;
    let data = rows(
        run(
            session(home.path())
                .arg("--jcore")
                .arg(std::env::var_os("JCORE").unwrap()),
            input,
        )
        .await
        .unwrap(),
        0,
    );
    assert_eq!(data[0]["results"][0]["out"], "first\n");
    assert_eq!(data[2]["status"], 2);
    assert_eq!(data[4]["results"][0]["out"], "changed\n");
    let context = &data[5]["results"][0]["context"];
    assert_eq!(context["definitions"][0]["path"], "src/lib.rs");
    assert_eq!(context["advisory"], true);
    assert_eq!(context["tests"], json!(["src/tests/check.rs"]));
}

#[cfg(target_os = "macos")]
#[test]
fn wrong_abi_is_rejected_before_initializers_run() {
    let home = TempDir::new().unwrap();
    let source = home.path().join("wrong.c");
    let library = home.path().join("libjcore.dylib");
    fs::write(
        &source,
        r#"
        #include <unistd.h>
        __attribute__((constructor)) static void init(void) { _exit(77); }
        void jcore_open_v1(void) {}
        void jcore_read_v1(void) {}
        void jcore_free_v1(void) {}
        #ifdef DATA_EXPORT
        int jcore_close_v1 = 1;
        #else
        void jcore_close_v10(void) {}
        #endif
    "#,
    )
    .unwrap();
    for case in ["-DMISSING_EXPORT", "-DDATA_EXPORT"] {
        assert!(
            std::process::Command::new("/usr/bin/cc")
                .args(["-dynamiclib", case])
                .arg(&source)
                .arg("-o")
                .arg(&library)
                .status()
                .unwrap()
                .success()
        );
        let output = std::process::Command::new(support::jbash(env!("CARGO_BIN_EXE_jbash")))
            .arg("--session")
            .arg("--jcore")
            .arg(&library)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("ABI v1"));
    }
}
