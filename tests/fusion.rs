//! Compare bytes, stage statuses and child creation with fusion enabled.
mod support;
use nix::sys::event::{EvFlags, EventFilter, FilterFlag, KEvent, Kqueue};
use std::{
    fs, io,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
};
use support::{TempDir, finish, run, shell};
use tokio::{io::AsyncWriteExt, process::Command};

fn jbash(home: &Path) -> Command {
    shell(&support::jbash(env!("CARGO_BIN_EXE_jbash")), home)
}

async fn compare(home: &Path, code: &str, native: bool) -> io::Result<()> {
    let args = ["-c", code, "test", "src", "src/a.rs"];
    let expected = run(jbash(home).arg("--no-fuse").args(args), "").await?;
    let actual = run(jbash(home).args(args), "").await?;
    assert_eq!(actual, expected, "{code}");
    if native {
        let reference = run(shell(Path::new("/bin/bash"), home).args(args), "").await?;
        assert_eq!(actual, reference, "{code}");
    }
    Ok(())
}

fn tree(home: &Path) -> io::Result<()> {
    let root = home.join("src");
    fs::create_dir_all(root.join("sub"))?;
    fs::write(root.join("a.rs"), b"fn a\nabc\nfn b\nfn c")?;
    for name in ["sub/space name.rs", ".dot.rs", "line\nbreak.rs", "東京.rs"] {
        fs::write(root.join(name), b"")?;
    }
    fs::write(root.join("binary"), b"fn a\nfn b\0fn c\n")?;
    symlink("a.rs", root.join("alias.rs"))?;
    symlink("missing", root.join("broken.rs"))?;
    symlink("..", root.join("sub/cycle"))?;
    Ok(())
}

#[tokio::test]
async fn statuses_and_quoting() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    tree(home)?;
    for code in [
        r#"find src -name '*.rs' | sort | head -20; echo "$? ${PIPESTATUS[*]}""#,
        r#"find "$1" -type f -name "*.rs" | sort | head -n 2"#,
        r#"find src -name '*.rs' -type f | wc -l"#,
        r#"/usr/bin/find src -name '*' | /usr/bin/sort"#,
        r#"cd src && find . -name '*.rs' | sort | head"#,
        r#"if find src -name '*.rs' | sort | head -2; then echo done; fi"#,
        r#"grep -n 'fn ' src/a.rs | head -n 2; echo "$? ${PIPESTATUS[*]}""#,
        r#"grep -Fn "fn " src/a.rs | head -3"#,
        r#"grep -F a src/a.rs | wc -l"#,
        r#"grep absent src/a.rs | head; echo "$? ${PIPESTATUS[*]}""#,
        r#"set -o pipefail; grep -F absent "$2" | wc -l; echo "$? ${PIPESTATUS[*]}""#,
        r#"set -eo pipefail; grep missing src/a.rs | wc -l; echo unreachable"#,
        r#"! grep absent src/a.rs | wc -l; echo "$? ${PIPESTATUS[*]}""#,
        r#"file=src/a.rs; for p in "$file" "$2"; do cat "$p" | wc -l; done"#,
        r#"n=$(grep -F 'fn ' src/a.rs | wc -l); printf '<%s>\n' "$n""#,
        r#"paths=$(find src -name '*.rs' | sort | head -n 2); printf '%s\n' "$paths""#,
        r#"cat src/binary | wc -l"#,
        r#"cat src/alias.rs | wc -l"#,
        r#"grep -F fn src/binary | wc -l"#,
        r#"find src -name "*.rs" | sort > saved; cat saved"#,
        r#"grep -n "$(printf 'fn ')" src/a.rs | head -n 2"#,
        r#"grep -n '^fn' src/a.rs | head -n 2"#,
        r#"echo 'fn x' > changing; grep -n fn changing | head -n 3 && printf '\nfn d\n' >>changing; grep -F fn changing | wc -l"#,
    ] {
        compare(home, code, true).await?;
    }
    Ok(())
}

#[tokio::test]
async fn fallback_before_effects() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    tree(home)?;
    let replacement = home.join("sort");
    fs::write(&replacement, b"#!/bin/sh\ncat >/dev/null\necho OVERRIDE\n")?;
    fs::set_permissions(&replacement, fs::Permissions::from_mode(0o700))?;
    for code in [
        "find missing -name '*.rs' | sort",
        "find src -name '[' | sort | head -n -1",
        "set -o pipefail; grep -F fn missing | wc -l",
        "set -x; cat src/a.rs | wc -l",
        "grep() { echo overridden; }; grep -F fn src/a.rs | wc -l",
        "sort() { cat >/dev/null; echo override; }; find src -name '*.rs' | sort",
        "PATH=$PWD:$PATH; find src -name '*.rs' | sort",
        "hash -p \"$PWD/sort\" sort; find src -name '*.rs' | sort",
        "shopt -s expand_aliases\nalias sort='wc -l'\nfind src -name '*.rs' | sort",
        "trap 'echo DEBUG' DEBUG; cat src/a.rs | wc -l",
        "set -u; cat \"$missing\" | wc -l",
        "LC_ALL=en_US.UTF-8; find src -name '*.rs' | sort",
        "cat src/a.rs | wc -l > saved; cat saved",
        "grep -F foo src/a.rs | head -0",
        "printf '%s\\n' foo | wc -l",
        "cat src/a.rs | wc -l | cat",
    ] {
        compare(home, code, false).await?;
    }
    Ok(())
}

// Hold the shell in read until kqueue is watching. An exit code alone cannot
// prove that a pipeline actually avoided external processes.
async fn forked(home: &Path, code: &str, fuse: bool) -> io::Result<bool> {
    let mut cmd = jbash(home);
    if !fuse {
        cmd.arg("--no-fuse");
    }
    let mut child = cmd.args(["-c", &format!("read go; {code}")]).spawn()?;
    let queue = Kqueue::new()?;
    let watch = KEvent::new(
        child.id().unwrap() as usize,
        EventFilter::EVFILT_PROC,
        EvFlags::EV_ADD,
        FilterFlag::NOTE_FORK | FilterFlag::NOTE_EXIT,
        0,
        0,
    );
    loop {
        match queue.kevent(&[watch], &mut [], None) {
            Err(nix::errno::Errno::EINTR) => continue,
            other => {
                other?;
                break;
            }
        }
    }
    child.stdin.take().unwrap().write_all(b"yes\n").await?;
    let mut event = [watch];
    let timeout = nix::libc::timespec {
        tv_sec: 5,
        tv_nsec: 0,
    };
    loop {
        match queue.kevent(&[], &mut event, Some(timeout)) {
            Err(nix::errno::Errno::EINTR) => continue,
            other => {
                assert_eq!(other?, 1);
                break;
            }
        }
    }
    let out = finish(child, 5).await?;
    assert!(
        out.status.success() && out.stderr.is_empty(),
        "{code} {out:?}"
    );
    Ok(event[0].fflags().contains(FilterFlag::NOTE_FORK))
}

#[test]
fn closed_output_matches_native() -> io::Result<()> {
    let tmp = TempDir::new()?;
    tree(tmp.path())?;
    for code in [
        "grep -n fn src/a.rs | head -2",
        "cat src/a.rs | wc -l",
        "find src -name '*.rs' | sort",
    ] {
        let invoke = |fuse: bool| -> io::Result<_> {
            let (reader, writer) = std::io::pipe()?;
            drop(reader);
            let mut child = jbash(tmp.path());
            if !fuse {
                child.arg("--no-fuse");
            }
            child
                .as_std_mut()
                .args(["-c", code])
                .stdout(writer)
                .output()
        };
        assert_eq!(invoke(true)?, invoke(false)?, "{code}");
    }
    Ok(())
}

#[tokio::test]
async fn utf8_literal_pipelines_skip_children_by_default() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    fs::write(home.join("text"), "first ä\r\n😀\né\ne\u{301}\nlast")?;
    for locale in ["C.UTF-8", "en_US.UTF-8"] {
        for pipeline in [
            "grep -F first text | wc -l",
            "grep -n -F 'é' text | head -2",
            "grep -F -n 'e\u{301}' text | head -2",
            "grep -nF '😀' text | wc -l",
            "grep -F absent text | wc -l",
        ] {
            let code = format!("LC_ALL={locale}; {pipeline}; echo \"$? ${{PIPESTATUS[*]}}\"");
            compare(home, &code, true).await?;
            assert!(!forked(home, &code, true).await?, "{code}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn split_fixed_flags_skip_children() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    tree(home)?;
    let code = "grep -n -F fn src/a.rs | head -2";
    compare(home, code, true).await?;
    assert!(!forked(home, code, true).await?);
    Ok(())
}

#[tokio::test]
async fn locale_fallback_keeps_native_stages() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    for (locale, bytes, arg) in [
        ("en_US.UTF-8", b"first\n\xff".as_slice(), "-F first"),
        ("C.UTF-8", b"first\n\0last", "-F first"),
        ("en_US.ISO8859-1", "first ä".as_bytes(), "-F first"),
        ("en_US.UTF-8", "K\nK\ns\nſ".as_bytes(), "-i k"),
    ] {
        fs::write(home.join("text"), bytes)?;
        let code = format!("LC_ALL={locale}; grep {arg} text | wc -l");
        compare(home, &code, true).await?;
        assert!(forked(home, &code, true).await?, "{code}");
    }
    Ok(())
}

#[tokio::test]
async fn bounded_fusion_avoids_children() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    tree(home)?;
    let find = "find src -name '*.rs' | sort | head -20";
    assert!(forked(home, find, false).await?);
    assert!(!forked(home, &format!("LC_ALL=C.UTF-8; {find}"), true).await?);
    assert!(
        forked(
            home,
            "LC_ALL=en_US.UTF-8; find src -name '*.rs' | sort",
            true
        )
        .await?
    );
    assert!(!forked(home, "unset LC_ALL; cat src/a.rs | wc -l", true).await?);
    assert!(
        !forked(
            home,
            "LC_ALL=en_US.UTF-8; grep -F fn src/a.rs | wc -l",
            true
        )
        .await?
    );
    for code in [
        find,
        "grep -n 'fn ' src/a.rs | head -2",
        "cat src/a.rs | wc -l",
        "if find src -name '*.rs' | wc -l; then :; fi",
        "n=$(grep -F fn src/a.rs | wc -l); echo \"$n\"",
    ] {
        assert!(!forked(home, code, true).await?, "{code}");
    }
    fs::write(home.join("src/a.rs"), "fn line\n".repeat(2000))?;
    assert!(forked(home, "grep -n fn src/a.rs | head -2", true).await?);
    Ok(())
}

#[tokio::test]
async fn concurrent_readers() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    tree(home)?;
    let readers = (0..30).map(|_| async {
        let output = run(
            jbash(home).args(["--fuse", "-c", "grep -F fn src/a.rs | wc -l"]),
            "",
        )
        .await?;
        assert_eq!(output.stdout, b"       3\n");
        assert!(output.stderr.is_empty() && output.status.success());
        Ok::<_, io::Error>(())
    });
    for result in futures::future::join_all(readers).await {
        result?;
    }
    Ok(())
}
