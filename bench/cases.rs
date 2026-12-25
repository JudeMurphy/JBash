//! Shell workloads and independently generated output for the file and array cases.
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use std::{fmt::Write, fs, io, path::Path};

pub const STANDARD: [&str; 11] = [
    "fresh-home",
    "warm",
    "warm-print",
    "builtins",
    "parse",
    "expand",
    "literals",
    "pipeline",
    "external",
    "large",
    "agent",
];

pub fn fixtures(home: &Path) -> io::Result<()> {
    fs::write(
        home.join("large.sh"),
        format!(
            "value=x\n{}echo \"${{#value}}\"\n",
            "value=\"${value}y\"\n: \"$value\"\n".repeat(256)
        ),
    )?;
    fs::create_dir(home.join("src"))?;
    fs::write(
        home.join("src/main.rs"),
        "fn main() {}\nfn test() {}\n".repeat(32),
    )
}

pub struct Case {
    pub args: Vec<String>,
    pub expected: Option<Vec<u8>>,
}

pub fn prepare(name: &str, home: &Path) -> io::Result<Case> {
    let mut expected = None;
    let mut params = Vec::new();
    let mut args = vec!["-c".into()];
    let size = || name.rsplit_once('-').unwrap().1.parse::<usize>().unwrap();
    let script = match name {
        "fresh-home" | "warm" | "first-launch" => ":".to_owned(),
        "warm-print" => "printf ready".into(),
        "echo-ready" => {
            expected = Some(b"ready\n".to_vec());
            "echo ready".into()
        }
        "builtins" => r#"i=0; while [ "$i" -lt 100 ]; do :; i=$((i+1)); done; echo "$i""#.into(),
        "parse" | "large" => {
            args.clear();
            if name == "parse" {
                args.push("-n".into());
            }
            "large.sh".into()
        }
        "expand" => {
            "v=alpha/beta; ".to_owned() + &r#"printf "%s:%s " "${v#*/}" "${v%/*}"; "#.repeat(48)
        }
        "literals" => {
            "printf \"%s\" ".to_owned()
                + &"src/agent/session/example/repository/subfolder/file.rs ".repeat(128)
        }
        "pipeline" => r"printf 'b\na\n' | /usr/bin/sort | /usr/bin/tr a-z A-Z".into(),
        "external" => "/usr/bin/true && ".repeat(4) + "/bin/echo ok",
        "find-head" => {
            let mut output = String::new();
            for i in 0..16 {
                let dir = format!("modules/pkg{i:02}");
                fs::create_dir_all(home.join(&dir))?;
                for file in 0..64 {
                    let ext = if file % 8 == 0 { "rs" } else { "txt" };
                    let path = format!("{dir}/item{file:02}.{ext}");
                    fs::write(home.join(&path), [])?;
                    if ext == "rs" && i * 8 + file / 8 < 20 {
                        writeln!(output, "{path}").unwrap();
                    }
                }
            }
            expected = Some(output.into_bytes());
            "find modules -name '*.rs' | sort | head -20".into()
        }
        "count-loop" | "check-loop" => {
            let mut output = String::new();
            for i in 0..16 {
                let file = format!("{name}-{i}.rs");
                fs::write(home.join(&file), "fn x() {}\n// comment\n".repeat(128))?;
                params.push(file.clone());
                if name == "count-loop" {
                    output.push_str("     128\n");
                } else {
                    writeln!(output, "{file}").unwrap();
                }
            }
            expected = Some(output.into_bytes());
            if name == "count-loop" {
                r#"for f in "$@"; do grep -F 'fn ' "$f" | wc -l; done"#
            } else {
                r#"for f in "$@"; do
    n=$(grep -F 'fn ' "$f" | wc -l) || exit 1
    if [ "$n" -eq 128 ]; then echo "$f"; fi
done"#
            }
            .into()
        }
        "agent" => "test -f src/main.rs && grep -n 'fn ' src/main.rs | head -n 3 &&
        sed -n '1,8p' src/main.rs && find src -name '*.rs' | sort && wc -l src/main.rs"
            .into(),
        "echo-loop" | "noop-loop" | "test-loop" => {
            params.extend((0..1024).map(|i| format!("src/module {i:04}/test.rs")));
            if name == "echo-loop" {
                expected = Some((params.join("\n") + "\n").into_bytes());
                r#"for p in "$@"; do echo "$p"; done"#
            } else {
                expected = Some(b"src/module 1023/test.rs\n".to_vec());
                if name == "noop-loop" {
                    r#"for p in "$@"; do :; done; printf '%s\n' "$p""#
                } else {
                    r#"for p in "$@"; do test -n "$p" || exit 1; done; printf '%s\n' "$p""#
                }
            }
            .into()
        }
        "cd-loop" => {
            params.resize(128, "src".into());
            expected = Some(b"src\n".repeat(128));
            r#"for d in "$@"; do
    cd "$d" || exit 1
    printf '%s\n' "${PWD##*/}"
    cd .. || exit 1
done
test -f src/main.rs"#
                .into()
        }
        "walk-loop" => {
            params.extend(
                ["main.rs", "missing file.rs", "", "."]
                    .repeat(256)
                    .into_iter()
                    .map(str::to_owned),
            );
            expected = Some(b"src/main.rs\n".repeat(256));
            r#"root=src
cd "$root" || exit 1
for f in "$@"; do
    if test -n "$f" && [ -f "$f" ]; then printf '%s/%s\n' "$root" "$f"; fi
done
cd .. && test -f src/main.rs"#
                .into()
        }
        "print-128" | "print-4096" | "print-8192" | "print-loop" | "print-double" => {
            let n = match name {
                "print-loop" => 1024,
                "print-double" => 128,
                _ => size(),
            };
            params.extend((0..n).map(|i| format!("src/mod_{i:04}/test.rs")));
            expected = Some((params.join("\n") + "\n").into_bytes());
            match name {
                "print-loop" => r#"for p in "$@"; do printf '%s\n' "$p"; done"#,
                "print-double" => r#"printf "%s\n" "$@" "#,
                _ => r#"printf '%s\n' "$@" "#,
            }
            .into()
        }
        "paths-128" | "paths-2048" => {
            params.extend((0..size()).map(|i| format!("module_{i:04}")));
            expected = Some(
                params
                    .iter()
                    .flat_map(|s| format!("src/app/{s}.rs\n").into_bytes())
                    .collect(),
            );
            r#"root="src/app"; ext=rs; for p in "$@"; do echo "$root/$p.$ext"; done"#.into()
        }
        "pairs-128" | "pairs-2048" | "pairs-8192" => {
            params.extend((0..size()).map(|i| format!("item_{i:04}")));
            r#"printf '%s:%s\n' "$@" "#.into()
        }
        "names-small" | "names" | "names-large" => {
            let n = match name {
                "names-small" => 32,
                "names" => 512,
                _ => 1024,
            };
            let mut paths = String::new();
            let mut basenames = String::new();
            for i in 0..n {
                writeln!(
                    paths,
                    "src/workspace/project{i:04}/tests/model_test_{i:04}.rs"
                )
                .unwrap();
                writeln!(basenames, "model_test_{i:04}.rs").unwrap();
            }
            fs::write(home.join(name), paths)?;
            expected = Some(basenames.into_bytes());
            params.push(name.into());
            r#"lines=$(/bin/cat "$1") || exit 1
nl='
'
rest=$lines$nl
while [ -n "$rest" ]; do
    entry=${rest%%"$nl"*}
    rest=${rest#*"$nl"}
    printf '%s\n' "${entry##*/}"
done"#
                .into()
        }
        "log-small" | "log-medium" | "log" | "log-large" | "test-log" | "test-log-large" => {
            let n = match name {
                "log-small" => 128,
                "log-medium" => 1024,
                "log" | "test-log" => 4096,
                _ => 32768,
            };
            let mut log = String::new();
            for i in 0..n {
                writeln!(log, "check test_package_{i:04} ... ok").unwrap();
            }
            fs::write(home.join(name), log)?;
            let mut hits = String::new();
            for i in (0..n).step_by(n / 64) {
                writeln!(hits, "test_package_{i:04}").unwrap();
            }
            expected = Some(hits.into_bytes());
            params.push(name.into());
            params.extend(
                (0..2 * n)
                    .step_by(n / 64)
                    .map(|i| format!("test_package_{i:04}")),
            );
            let query = if name.starts_with("test-") {
                r#"if [[ $log == *"$term"* ]]; then printf '%s\n' "$term"; fi"#
            } else {
                r#"case "$log" in *"$term"*) printf '%s\n' "$term";; esac"#
            };
            format!(
                r#"log=$(/bin/cat "$1") || exit 1
shift
for term in "$@"; do
    {query}
done"#
            )
        }
        "case-128" | "case-2048" | "case-8192" => {
            params.extend(
                (0..size()).map(|i| format!("src/module_{i:04}.{}", ["rs", "py", "txt"][i % 3])),
            );
            r#"for f in "$@"; do case "$f" in src/*.rs|src/*.py) printf "%s\n" "$f";; esac; done"#
                .into()
        }
        "glob-128" | "glob-4096" | "glob-all-4096" | "glob-class-4096" | "glob-files-4096"
        | "glob-tree-64" | "glob-tree-512" => {
            let n = size();
            let tree = name.starts_with("glob-tree-");
            let mut output = String::new();
            for group in 0..if tree { n } else { 1 } {
                let dir = if tree {
                    format!("tree-{n}/pkg-{group:04}/src")
                } else {
                    format!("flat-{n}")
                };
                let path = home.join(&dir);
                let create = !path.is_dir();
                if create {
                    fs::create_dir_all(&path)?;
                    fs::write(path.join(".hidden.rs"), [])?;
                }
                for i in 0..if tree { 8 } else { n } {
                    let ext = if i % 4 == 0 { "rs" } else { "txt" };
                    let filename = format!("module_{i:05} file.{ext}");
                    if create {
                        fs::write(path.join(&filename), [])?;
                    }
                    if ext == "rs" || name == "glob-all-4096" {
                        writeln!(output, "{dir}/{filename}").unwrap();
                    }
                }
            }
            expected = Some(output.into_bytes());
            match name {
                "glob-all-4096" => r#"printf '%s\n' flat-4096/*"#.into(),
                "glob-class-4096" => r#"printf '%s\n' flat-4096/module_[0-9]*.rs"#.into(),
                "glob-files-4096" => r#"for f in flat-4096/*.rs; do if [ -f "$f" ]; then printf '%s\n' "$f"; fi; done"#.into(),
                _ if tree => format!(r#"printf '%s\n' tree-{n}/pkg-*/src/*.rs"#),
                _ => format!(r#"printf '%s\n' flat-{n}/*.rs"#),
            }
        }
        "file-tests" => {
            expected = Some(b"src/main.rs\nlarge.sh\n".repeat(256));
            params.extend(
                ["src/main.rs", "src/absent", "src", "large.sh"]
                    .repeat(256)
                    .into_iter()
                    .map(str::to_owned),
            );
            r#"for f in "$@"; do if [ -f "$f" ]; then echo "$f"; fi; done"#.into()
        }
        "uri" | "uri-small" => {
            let n = if name == "uri" { 192 } else { 3 };
            let payload = BASE64.encode((0..=255).collect::<Vec<u8>>().repeat(n));
            fs::write(
                home.join(name),
                format!("data:application/octet-stream;base64,{payload}"),
            )?;
            expected = Some((payload + "\n").into_bytes());
            params.push(name.into());
            r#"uri=$(<"$1"); printf '%s\n' "${uri##*,}""#.into()
        }
        "manifest" | "manifest-small" | "manifest-large" | "read-large" => {
            let n = match name {
                "manifest" => 320,
                "manifest-small" => 64,
                _ => 32768,
            };
            let mut data = String::new();
            for i in 0..n {
                writeln!(data, "src/project{i:05}/tests/model_test.rs: OK\r").unwrap();
            }
            if name == "read-large" {
                fs::write(home.join("report"), &data)?;
                expected = Some(data.into_bytes());
                r#"data=$(<report); printf '%s\n' "$data""#.into()
            } else {
                fs::write(home.join(name), &data)?;
                expected = Some(data.replace("src", "lib").into_bytes());
                params.push(name.into());
                r#"paths=$(<"$1"); printf '%s\n' "${paths//src/lib}""#.into()
            }
        }
        "long-words" => format!(
            "for x in {}; do : {}; done",
            "x ".repeat(256),
            ("a".repeat(4096) + " ").repeat(4)
        ),
        "batch-128" | "batch-1024" | "batch-4096" | "batch-8192" | "batch-16384"
        | "batch-args-4096" | "batch-wide-4096" | "batch-join-4096" => {
            let n = size();
            let mut output = String::new();
            for i in 0..n {
                let path = format!("src/project/module_{i:05}.rs");
                output.push_str(&path);
                output.push(if i % 2 == 0 { ':' } else { '\n' });
                params.push(path);
            }
            expected = Some(output.into_bytes());
            match name {
                "batch-args-4096" => r#"for ((i=1;i<=$#;i+=2)); do printf '%s:%s\n' "${@:i:2}"; done"#,
                "batch-wide-4096" => r#"files=("$@"); for ((i=0;i<${#files[@]};i+=16)); do printf '%s:%s\n' "${files[@]:i:16}"; done"#,
                "batch-join-4096" => r#"files=("$@"); IFS=:; for ((i=0;i<${#files[@]};i+=2)); do printf '%s\n' "${files[*]:i:2}"; done"#,
                _ => r#"files=("$@"); for ((i=0;i<${#files[@]};i+=2)); do printf '%s:%s\n' "${files[@]:i:2}"; done"#,
            }.into()
        }
        "progress-128" | "progress-1024" | "progress-4096" | "progress-8192" | "progress-12288"
        | "queue-4096" | "distinct-4096" | "argc-4096" => {
            let n = size();
            let mut output = String::new();
            for i in 0..n {
                let (index, count) = match name {
                    "queue-4096" => (i, i + 1),
                    "distinct-4096" => (i / 2, i / 2 + 1),
                    _ => (i, n),
                };
                let path = format!("src/project/module_{index:05}.rs");
                writeln!(output, "{}/{count}: {path}", i + 1).unwrap();
                params.push(path);
            }
            expected = Some(output.into_bytes());
            match name {
                "queue-4096" => r#"files=(); i=0; for p in "$@"; do files+=("$p"); printf '%s/%s: %s\n' "$((++i))" "${#files[@]}" "$p"; done"#,
                "distinct-4096" => r#"declare -A seen; i=0; for p in "$@"; do seen["$p"]=1; printf '%s/%s: %s\n' "$((++i))" "${#seen[@]}" "$p"; done"#,
                "argc-4096" => r#"i=0; for p in "$@"; do printf '%s/%s: %s\n' "$((++i))" "${#@}" "$p"; done"#,
                _ => r#"files=("$@"); i=0; for p in "${files[@]}"; do printf '%s/%s: %s\n' "$((++i))" "${#files[@]}" "$p"; done"#,
            }.into()
        }
        "trim-64" | "trim-512" | "trim-1024" | "trim-2048" | "trim-4096" | "trim-tail-1024"
        | "trim-multi-1024" => {
            let mut log = String::from("BEGIN_DIAGNOSTICS\n");
            for i in 0..size() {
                writeln!(log, "test module {i:04}: 000 warnings").unwrap();
            }
            log.push_str("SUMMARY\nEND_DIAGNOSTICS");
            params.push(name.into());
            let script = match name {
                "trim-tail-1024" => {
                    log.insert_str(0, "build passed\n");
                    r#"report=$(<"$1") || exit 1
printf '%s' "${report%BEGIN_DIAGNOSTICS*END_DIAGNOSTICS}""#
                }
                "trim-multi-1024" => {
                    log.push_str("\nbuild passed");
                    r#"report=$(<"$1") || exit 1
printf '%s' "${report#BEGIN_DIAGNOSTICS*SUMMARY*END_DIAGNOSTICS}""#
                }
                _ => {
                    log.push_str("\nbuild passed");
                    r#"report=$(<"$1") || exit 1
printf '%s' "${report#BEGIN_DIAGNOSTICS*END_DIAGNOSTICS}""#
                }
            };
            fs::write(home.join(name), log)?;
            expected = Some(if name == "trim-tail-1024" {
                b"build passed\n".to_vec()
            } else {
                b"\nbuild passed".to_vec()
            });
            script.into()
        }
        "records-128" | "records-1024" | "records-4096" | "records-8192" | "records-16384"
        | "bounds-1024" | "bounds-4096" => {
            // A fixed-width manifest. Each row starts with an eight-digit ID.
            let n = size();
            let mut report = String::with_capacity(512 * n);
            let mut ids = String::new();
            params.push(name.into());
            for i in 0..n {
                params.push(report.len().to_string());
                writeln!(report, "{i:08} {:<502}", format!("src/module_{i}/test.rs")).unwrap();
                writeln!(ids, "{i:08}").unwrap();
            }
            fs::write(home.join(name), report)?;
            expected = Some(ids.into_bytes());
            if name.starts_with("bounds-") {
                r#"data=$(<"$1") || exit 1
shift
for pos in "$@"; do
    [[ $pos -lt ${#data} ]] || exit 1
    printf '%s\n' "${data:pos:8}"
done"#
            } else {
                r#"data=$(<"$1") || exit 1
shift
for pos in "$@"; do
    printf '%s\n' "${data:pos:8}"
done"#
            }
            .into()
        }
        "concat-128" | "concat-1024" | "concat-4096" | "concat-8192" => {
            let n = size();
            expected = Some(vec![b'x'; 1024 * n]);
            params.push("x".repeat(1024));
            params.resize(n + 1, "1".into());
            r#"report=""; p=$1; shift; for x in "$@"; do report="$report$p"; done; printf "%s" "$report""#.into()
        }
        _ => {
            let (decl, index, n) = match name.rsplit_once('-') {
                Some((
                    kind @ ("append-assoc" | "append-indexed"),
                    "128" | "1024" | "4096" | "8192",
                )) => {
                    if kind == "append-indexed" {
                        ("a=()", "1", size())
                    } else {
                        ("declare -A a", "unit", size())
                    }
                }
                _ => return Err(io::Error::other(format!("unknown benchmark {name}"))),
            };
            expected = Some(vec![b'x'; 1024 * n]);
            params.push("x".repeat(1024));
            params.resize(n + 1, "1".into());
            format!(
                r#"{decl}; p=$1; shift; for x in "$@"; do a[{index}]+="$p"; done; printf "%s" "${{a[{index}]}}""#
            )
        }
    };
    args.push(script);
    if !params.is_empty() {
        args.push("test".into());
        args.extend(params);
    }
    Ok(Case { args, expected })
}
