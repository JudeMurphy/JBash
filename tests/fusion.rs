//! Compare bytes, stage statuses and child creation with fusion enabled.
#[path = "../vendor/brush-core/src/harmless.rs"]
mod harmless;
mod support;
use futures::{StreamExt, TryStreamExt, stream};
use nix::sys::event::{EvFlags, EventFilter, FilterFlag, KEvent, Kqueue};
use std::{
    fs, io,
    os::{
        fd::AsRawFd,
        unix::fs::{PermissionsExt, symlink},
    },
    path::Path,
    time::Duration,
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
async fn path_words_next_to_operators_and_expansions() -> io::Result<()> {
    let tmp = TempDir::new()?;
    compare(
        tmp.path(),
        r#"p=src/lib-123;test -n "$p"&&printf '%s\n' "$p"/a_b.ts "x:$((10+20))" \
            $(printf '%s' path.123) a\=b 'dir/тест' x\
yz;:||echo skipped
cat <<-TAG
$p/long-name.txt
TAG
echo "$?:$PIPESTATUS""#,
        true,
    )
    .await
}

#[tokio::test]
async fn glob_contains_quoted_text_and_preserves_boundaries() -> io::Result<()> {
    let tmp = TempDir::new()?;
    compare(
        tmp.path(),
        r#"
        for i in {1..20}; do
            for x in '' 'a' 'aaa' 'fn' 'fn a' 'a fn' 'a fn b' 'a*b' '*' 'src/東京/🙂'; do
                case "$x" in
                    *fn*) echo function;;
                    *'東京'*) echo path;;
                    *'*'*) echo literal;;
                    *aa*) echo repeated;;
                    *) echo other;;
                esac
                if [[ "$x" == *'🙂'* ]]; then echo emoji; fi
            done
        done
        "#,
        true,
    )
    .await
}

#[tokio::test]
async fn parameter_cuts_keep_first_last_and_utf8_boundaries() -> io::Result<()> {
    let tmp = TempDir::new()?;
    compare(
        tmp.path(),
        r#"
        for i in {1..20}; do
            for x in '' / // 'src/東京/a b.rs' 'a///b' 'x/' '/x' 'aλ/ß/🙂' \
                'src/a/src/b' 007 -1 'a::b:c:' ':end:' 'none'; do
                printf '<%s>|%s|%s|%s\n' "${x#*/}" "${x##*/}" "${x%/*}" "${x%%/*}"
                printf '<%s>|%s|%s|%s\n' "${x#*:}" "${x##*:}" "${x%:*}" "${x%%:*}"
                printf '<%s>|%s|%s\n' "${x##*src/}" "${x%::*}" "${x%.rs}"
            done
        done
        "#,
        true,
    )
    .await
}

#[tokio::test]
async fn literal_substitution_preserves_utf8_and_word_boundaries() -> io::Result<()> {
    let tmp = TempDir::new()?;
    compare(
        tmp.path(),
        r#"
        for i in {1..24}; do
            for path in 'src/東京/a b.rs' 'a///b' 'a  b' '////' '' 'çà/βπ' 0 007 -21; do
                printf '[%s]<%s>\n' "${path//\//_}" "${path// /-}"
                printf '%s\n' "${path//\//_}:${path// /-}" "x${path//\//_}"
                printf '%s\n' "${path/ /-}" "${path// }" "${path//\//::}"
                x=${path//\//_}; printf '%s\n' "$x"
            done
        done
        "#,
        true,
    )
    .await
}

#[tokio::test]
async fn read_keeps_ascii_field_boundaries_and_protected_delimiters() -> io::Result<()> {
    let tmp = TempDir::new()?;
    compare(
        tmp.path(),
        r#"
        printf '%s\n' 'a.rs:3:one' ':b::' 'x::y' 'a:2:b:c:' 'a\:b:5:c' \
            '東京:4:two words' $'a\t:  b\tc' 'a b : c' ':end:' '' >rows
        while IFS=: read -r a b c; do
            printf '<%s><%s><%s>\n' "$a" "$b" "$c"
        done <rows
        echo "$? ${PIPESTATUS[*]} <$a> <$b> <$c>"
        while IFS=' :' read a b; do
            printf '<%s>[%s]\n' "$a" "$b"
        done <rows
        while IFS=$' :\t' read -r a b; do
            printf '<%s>[%s]\n' "$a" "$b"
        done <rows
        "#,
        true,
    )
    .await
}

#[tokio::test]
async fn empty_ifs_keeps_whole_fields_and_empty_targets() -> io::Result<()> {
    let tmp = TempDir::new()?;
    compare(
        tmp.path(),
        r#"
        printf '%s\n' first ' a:b ' '' 'x\ y' 'a:b:c' '*' '東京' $'\tend  ' >fields
        while IFS= read -r a b; do
            printf '<%s>[%s]\n' "$a" "$b"
        done <fields
        echo "$? ${PIPESTATUS[*]} <$a> <$b>"
        while IFS= read -r; do
            printf '[%s]\n' "$REPLY"
        done <fields
        while IFS=: read -r a b; do
            printf '<%s>[%s]\n' "$a" "$b"
        done <fields
        "#,
        true,
    )
    .await
}

#[tokio::test]
async fn repeated_formats_preserve_arguments_and_assignment_order() -> io::Result<()> {
    let tmp = TempDir::new()?;
    compare(
        tmp.path(),
        r#"
        n=0
        for file in src/a.rs 'two words' '*.rs' '' 'x\y' -v 'a;b' dir/end; do
            printf '%s\0' "$file" "${file##*/}"
            printf '%%[%s=%s]\n' path "$file" leaf "${file##*/}"
            printf -v cmd '%q ' git add -- "$file"
            printf '<%s>\n' "$cmd"
            printf -v file '<%s>' "$file" "$file"
            printf '%03d:' "$((n++))" "$((n++))"
            printf '%s\n' "$file"
        done
        echo "$? ${PIPESTATUS[*]} <$n> <$file>"
        "#,
        true,
    )
    .await
}

#[tokio::test]
async fn incomplete_and_non_consuming_formats_use_the_builtin() -> io::Result<()> {
    let tmp = TempDir::new()?;
    compare(
        tmp.path(),
        r#"
        for name in a b c d e f g h; do
            printf '[%s:%s]\n' "$name" two three
            printf '%%\n' "$name" other
            printf 'literal' "$name"
            printf -v saved '%s\0' "$name" other
            printf '<%s>\n' "$saved"
        done
        "#,
        false,
    )
    .await
}

#[tokio::test]
async fn quoted_paths_and_nul_records_preserve_loop_output() -> io::Result<()> {
    let tmp = TempDir::new()?;
    compare(
        tmp.path(),
        r#"
        for file in src/a.rs 'two words' '*.rs' '' '$HOME' -x 'a;b' 'a\b' 'src/end'; do
            printf 'git add -- %q\n' "$file"
            printf -v cmd '%s: %q' 'path' "$file"
            printf '%s\n' "$cmd"
        done
        echo "$? ${PIPESTATUS[*]} <$cmd>"
        for file in src/a.rs 'two words' '' '東京' $'line\nbreak' 'x\y' '*.rs' end; do
            printf '%s\0' "$file"
            printf '%s\0%%:%s\0' "$file" "${file##*/}"
        done
        echo "$? ${PIPESTATUS[*]} <$file>"
        "#,
        true,
    )
    .await
}

#[tokio::test]
async fn quoted_format_modifiers_and_octal_escapes_fall_back() -> io::Result<()> {
    let tmp = TempDir::new()?;
    compare(
        tmp.path(),
        r#"
        for file in a b 'two words' '' '$HOME' '*.rs' 'a,b' end; do
            printf '%7q|%-q\n' "$file" "$file"
        done
        for file in a b c d e f g h; do
            printf '%s\011%s\000' "$file" "$file"
            printf -v saved '%s\0' "$file"
            printf '<%s>\n' "$saved"
        done
        "#,
        false,
    )
    .await
}

#[tokio::test]
async fn nul_delimited_paths_keep_newlines_and_input_position() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    let rows = "a.rs\0 dir/space \0a\nb\0\0*\0東京\0a\\b\0";
    fs::write(home.join("index"), rows.repeat(20) + "partial\nrecord")?;
    compare(
        home,
        r#"
        while IFS= read -r -d '' file; do
            printf '%s\0' "$file"
        done <index
        echo "$? ${PIPESTATUS[*]} <$file> <$IFS>"
        { n=0
          while IFS= read -d "" -r file; do
              n=$((n+1))
              [ "$n" = 23 ] && break
          done
          IFS= read -r -d '' next
          echo "$n <$file> <$next>"
        } <index
        /bin/cat index | while IFS= read -rd '' file; do
            printf '<%s>\n' "$file"
        done
        echo "$? ${PIPESTATUS[*]}"
        "#,
        true,
    )
    .await
}

#[tokio::test]
async fn short_reads_resume_after_eof_and_append() -> io::Result<()> {
    let tmp = TempDir::new()?;
    compare(
        tmp.path(),
        r#"
        printf '%s\n' a b c d e f g h >rows
        { read -r first
          while IFS= read -r file; do printf '(%s)' "$file"; done
          echo "$? <$first> <$file>"
          printf '%s\n' i j k l m n >>rows
          while IFS= read -r file; do printf '[%s]' "$file"; done
          printf '%s' tail >>rows
          IFS= read -r last
          echo "$? <$last>"
        } <rows
        "#,
        true,
    )
    .await
}

#[tokio::test]
async fn ansi_quoted_loop_words_and_tab_separated_reads() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    let rows = "A\tlib.rs\nD\told.rs\nM\t\tname with spaces\nR\t東京\tnew\nM\t*a\\b\n";
    fs::write(home.join("index"), rows.repeat(20) + "A\tpartial")?;
    compare(
        home,
        r#"
        while IFS=$'\t' read -r kind file; do
            [ "$kind" = D ] && continue
            printf '%s%s%s\n' "$kind" $'\x09' "$file"
        done <index
        echo "$? ${PIPESTATUS[*]} <$kind> <$file> <$IFS>"
        { n=0
          while IFS=$'\011' read -r kind file; do
              n=$((n+1))
              [ "$n" = 22 ] && break
          done
          IFS= read -r next
          echo "$n <$file> <$next>"
        } <index
        for i in a b c d e f g h; do
            printf '%s|%s|%s\n' $'a\nb' $'literal $i' $'\\'
        done
        for i in a b c d e f g h; do
            printf '%s|%s\n' $'it\'s' $'a'"$i"$'b'
        done
        "#,
        true,
    )
    .await
}

#[tokio::test]
async fn file_predicates_observe_links_permissions_and_negation() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    tree(home)?;
    fs::write(home.join("empty"), b"")?;
    fs::set_permissions(home.join("src/a.rs"), fs::Permissions::from_mode(0o700))?;
    fs::set_permissions(home.join("empty"), fs::Permissions::from_mode(0o400))?;
    compare(
        home,
        r#"
        for f in src src/a.rs src/alias.rs src/broken.rs 'src/space name.rs' empty absent '' '!' '-r' /dev/null; do
            for op in -s -r -w -x -f -d -L -h -e; do
                [ "$op" "$f" ]; printf '%s:%s ' "$?" "${PIPESTATUS[*]}"
                test ! "$op" "$f"; printf '%s:%s\n' "$?" "${PIPESTATUS[*]}"
            done
        done
        : >moving; [ -s moving ]; echo "$?"
        echo data >moving; [ ! -s moving ]; echo "$?"
        [ ! = ! ]; echo "$?"
        test(){ echo override; return 7; }
        test ! -x src/a.rs; echo "$?"
        "#,
        true,
    )
    .await
}

#[tokio::test]
async fn negated_string_tests_preserve_empty_arguments_and_status() -> io::Result<()> {
    let tmp = TempDir::new()?;
    compare(
        tmp.path(),
        r#"
        for f in a b '' 'two words' '' '*' -n '!' -z 東京 '' tail; do
            [ ! -z "$f" ] && printf '<%s>\n' "$f"
            test ! -n "$f" || printf '%s\n' "$f"
        done
        echo "$? ${PIPESTATUS[*]} <$_>"
        set -e
        for f in a '' b '' c '' d '' e ''; do
            if [ ! -n "$f" ]; then echo empty; else echo full; fi
        done
        "#,
        true,
    )
    .await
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
        r#"export JBASH_TEST_SCOPE=global
        show() { head -n 1 src/a.rs; /usr/bin/printenv JBASH_TEST_SCOPE; }
        shadow() { local JBASH_TEST_SCOPE=local; export JBASH_TEST_SCOPE; show; }
        show; shadow; JBASH_TEST_SCOPE=temporary show; show
        unset JBASH_TEST_SCOPE; show; echo "$? ${PIPESTATUS[*]}""#,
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

/// Only a build for tests can be asked for a fault.
#[cfg(debug_assertions)]
#[tokio::test]
async fn a_fault_in_a_read_leaves_the_work_to_the_programs() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    tree(home)?;
    let code = "head -n 1 src/a.rs; echo $?; x=$(grep -c fn src/a.rs | cat); echo $x; exit 3";
    let expected = run(jbash(home).args(["--no-fuse", "-c", code]), "").await?;
    let mut shell = jbash(home);
    let actual = run(shell.env("JBASH_TEST_FAULT", "1").args(["-c", code]), "").await?;
    assert_eq!(actual.status, expected.status);
    assert_eq!(actual.stdout, expected.stdout);
    let faults = String::from_utf8_lossy(&actual.stderr);
    assert_eq!(faults.matches("asked for").count(), 2, "each read met it");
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
    let (forked, out) = watch_command(home, code, fuse).await?;
    assert!(
        out.status.success() && out.stderr.is_empty(),
        "{code} {out:?}"
    );
    Ok(forked)
}

async fn watch_command(
    home: &Path,
    code: &str,
    fuse: bool,
) -> io::Result<(bool, std::process::Output)> {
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
    let out = finish(child, 20).await?;
    Ok((event[0].fflags().contains(FilterFlag::NOTE_FORK), out))
}

#[test]
fn closed_output_matches_native() -> io::Result<()> {
    let tmp = TempDir::new()?;
    tree(tmp.path())?;
    for code in [
        "grep -n fn src/a.rs | head -2",
        "cat src/a.rs | wc -l",
        "cat src/a.rs",
        "head -n 1 src/a.rs",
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

#[test]
fn batch_search_on_a_closed_reader_with_sigpipe_suppressed() -> io::Result<()> {
    use nix::libc;
    use nix::sys::signal::{SigSet, Signal};
    use std::os::{fd::AsRawFd as _, unix::net::UnixStream};
    let Some(exe) = std::env::var_os("JBASH_TEST_JUTILS") else {
        return Ok(());
    };
    let tmp = TempDir::new()?;
    let home = tmp.path();
    tree(home)?;
    fs::create_dir_all(home.join(".local/bin"))?;
    symlink(exe, home.join(".local/bin/jutils"))?;
    let mut blocked = SigSet::empty();
    blocked.add(Signal::SIGPIPE);
    for kind in ["mask", "socket", "pipe"] {
        let (reader, writer) = std::io::pipe()?;
        drop(reader);
        let (socket, _peer) = UnixStream::pair()?;
        if kind == "socket" {
            let on = 1i32;
            // SAFETY: setsockopt reads one integer on this test's socket.
            let rc = unsafe {
                libc::setsockopt(
                    socket.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_NOSIGPIPE,
                    (&raw const on).cast(),
                    size_of::<i32>() as _,
                )
            };
            assert_eq!(rc, 0);
            socket.shutdown(std::net::Shutdown::Write)?;
        } else if kind == "pipe" {
            // SAFETY: only set the output flag on this test's pipe.
            let rc = unsafe { libc::fcntl(writer.as_raw_fd(), libc::F_SETNOSIGPIPE, 1) };
            assert_eq!(rc, 0);
        }
        for flag in ["", "-N ", "-n "] {
            let code = format!(
                r#"LC_ALL=C ~/.local/bin/jutils batch rg {flag}'fn|abc' src/a.rs :: head -1; echo "$? ${{PIPESTATUS[*]}}" >&2"#
            );
            let invoke = |mut cmd: Command| -> io::Result<_> {
                if kind == "mask" {
                    // SAFETY: only change the child's signal mask between fork and exec.
                    unsafe {
                        cmd.pre_exec(move || blocked.thread_block().map_err(io::Error::from))
                    };
                }
                let cmd = cmd.as_std_mut().args(["-c", &code]);
                if kind == "socket" {
                    cmd.stdout(std::os::fd::OwnedFd::from(socket.try_clone()?));
                } else {
                    cmd.stdout(writer.try_clone()?);
                }
                cmd.output()
            };
            let reference = invoke(shell(Path::new("/bin/bash"), home))?;
            assert!(reference.status.success());
            assert_eq!(reference.stderr, b"0 0\n");
            let mut control = jbash(home);
            control.arg("--no-fuse");
            assert_eq!(invoke(control)?, reference, "{kind} {flag}");
            assert_eq!(invoke(jbash(home))?, reference, "{kind} {flag}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn reads_share_the_shell_and_preserve_status() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    tree(home)?;
    let code = r#"set -o pipefail
        grep -n -F fn src/a.rs
        printf '%s\n' "$?" "${PIPESTATUS[*]}" "$_"
        grep -F absent src/a.rs
        printf '%s\n' "$?" "${PIPESTATUS[*]}"
        sed -n '2,3p' src/a.rs
        head -n 2 src/a.rs
        tail -n 2 src/a.rs
        wc -l src/a.rs
        cat src/a.rs
        cut -b1-2 src/a.rs
        nl -ba src/a.rs
        ls -1 src
        cat src/a.rs | tr a z
        cd src
        for f in a.rs a.rs; do wc -l "$f"; done
        sed -n 2,3p a.rs | wc -l
        grep -F absent a.rs | head -n 2
        echo "$? ${PIPESTATUS[*]}"
        hash -t grep"#;
    compare(home, code, true).await?;
    assert!(forked(home, code, false).await?);
    assert!(!forked(home, code, true).await?);

    let mode =
        "export COMMAND_MODE=unix2003; grep -nF fn src/a.rs | wc -l; echo \"$? ${PIPESTATUS[*]}\"";
    compare(home, mode, true).await?;
    assert!(!forked(home, mode, true).await?);
    assert!(forked(home, "export COMMAND_MODE=legacy; cat src/a.rs", true).await?);

    // Also exercise a real paired CLI when running the cross-repository checks.
    if let Some(exe) = std::env::var_os("JBASH_TEST_JUTILS") {
        let bin = home.join(".local/bin");
        fs::create_dir_all(&bin)?;
        symlink(exe, bin.join("jutils"))?;
        let script = r#"PATH=$HOME/.local/bin:$PATH
            jutils grep -nF fn src/a.rs
            LC_ALL=C ~/.local/bin/jutils batch head -n 2 src/a.rs ::: wc -l src/a.rs
            export COMMAND_MODE=unix2003
            LC_ALL=C ~/.local/bin/jutils batch grep -nF fn src/a.rs :: head -n 2 ::: cat src/a.rs :: tail -1
            LC_ALL=C ~/.local/bin/jutils batch rg -n fn src/a.rs ::: wc -l src/a.rs
            echo "$? ${PIPESTATUS[*]} $_""#;
        compare(home, script, false).await?;
        assert!(!forked(home, script, true).await?);
        let preview = r#"LC_ALL=C ~/.local/bin/jutils batch tail -2 src/a.rs :: cut -c1-3 ::: head -n 1 src/a.rs :: cut -c1-2
            echo "$? ${PIPESTATUS[*]} $_""#;
        compare(home, preview, true).await?;
        assert!(forked(home, preview, false).await?);
        assert!(!forked(home, preview, true).await?);
        let mut log = b"E12: early\n".to_vec();
        log.extend_from_slice(&b"normal row here\n".repeat(1 << 16));
        log.extend_from_slice(b"W17: late");
        fs::write(home.join("checks"), log)?;
        let hits = r#"u=~/.local/bin/jutils
            LC_ALL=C "$u" batch rg -n 'fn|abc' src/a.rs :: head -2 ::: rg -nF fn src/a.rs :: head -n 3 :: cut -c1-4
            LC_ALL=C "$u" batch rg -nF fn src/a.rs :: cut -c1-4 ::: rg -n 'fn|abc' src/a.rs :: cut -c1-3 :: head -1
            LC_ALL=C "$u" batch rg -n 'fn|abc' src/a.rs :: tail -2 ::: rg -nF fn src/a.rs :: tail -1 :: cut -c1-3
            LC_ALL=C "$u" batch rg '^fn' src/a.rs :: cut -c1-3 :: tail -n 2
            LC_ALL=C "$u" batch rg -n 'early|unknown' checks :: tail -5 ::: rg -n '^[EW][0-9]+:' checks :: tail -2
            echo "$? ${PIPESTATUS[*]} $_""#;
        compare(home, hits, true).await?;
        assert!(forked(home, hits, false).await?);
        assert!(!forked(home, hits, true).await?);
        let bare = r#"u=~/.local/bin/jutils
            LC_ALL=C "$u" batch rg 'fn|abc' src/a.rs :: head -2
            LC_ALL=C "$u" batch rg -N '^fn' src/a.rs :: head -1 :: cut -c1-3
            LC_ALL=C "$u" batch rg 'abc|zzz' src/a.rs :: cut -c1-2 :: head -1"#;
        compare(home, bare, true).await?;
        let no_hit = r#"LC_ALL=C ~/.local/bin/jutils batch rg 'miss|none' checks :: head -5"#;
        let (spawned, out) = watch_command(home, no_hit, true).await?;
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        assert_eq!(out.stderr, b"jutils: rg before :: returned 1\n");
        assert!(!spawned, "a single miss launched JUtils");
        assert!(!forked(home, bare, true).await?);
        let closed_diagnostics = |fuse: bool| -> io::Result<_> {
            let (reader, writer) = std::io::pipe()?;
            drop(reader);
            let mut cmd = jbash(home);
            if !fuse {
                cmd.arg("--no-fuse");
            }
            cmd.as_std_mut()
                .args(["-c", &format!("{no_hit}; echo \"$?\"")])
                .stderr(writer)
                .output()
        };
        assert_eq!(closed_diagnostics(true)?, closed_diagnostics(false)?);
        for code in [
            r#"LC_ALL=C ~/.local/bin/jutils batch rg -N 'miss|none' src/a.rs :: cut -c1-2 :: head -2; echo "$? ${PIPESTATUS[*]} $_""#,
            "LC_ALL=C ~/.local/bin/jutils batch rg 'miss|none' src/a.rs :: head -1 2>/dev/null",
            "LC_ALL=C ~/.local/bin/jutils batch rg 'miss|none' src/a.rs :: head -1 | cat",
            "LC_ALL=C ~/.local/bin/jutils batch rg 'fn|abc' src/a.rs :: head -2 ::: rg -N '^fn' src/a.rs :: head -1 :: cut -c1-3",
            "LC_ALL=C ~/.local/bin/jutils batch rg 'miss|absent' src/a.rs :: head -5 ::: head -1 src/a.rs",
            "LC_ALL=C ~/.local/bin/jutils batch rg -n miss src/a.rs :: head -5 ::: head -1 src/a.rs",
            "LC_ALL=C ~/.local/bin/jutils batch rg -n fn src//a.rs :: head -1",
            "export RIPGREP_CONFIG_PATH=custom; ~/.local/bin/jutils batch rg -n fn src/a.rs :: head -1",
            "LC_ALL=C ~/.local/bin/jutils batch rg -n miss src/a.rs :: cut -c1-3 :: head -1",
            "LC_ALL=C ~/.local/bin/jutils batch rg -n miss src/a.rs :: tail -2",
        ] {
            compare(home, code, true).await?;
        }
        let configured =
            "RIPGREP_CONFIG_PATH=custom; ~/.local/bin/jutils batch rg -n fn src/a.rs :: head -1";
        assert!(forked(home, configured, true).await?);
        // Bash 5.3 keeps the last argument from before the pipeline. macOS Bash 3.2 clears it.
        let piped = r#"set -o pipefail; ~/.local/bin/jutils batch tail -2 src/a.rs :: cut -c1-1 | wc -c
            echo "$? ${PIPESTATUS[*]} $_""#;
        compare(home, piped, false).await?;
        let result = run(jbash(home).args(["-c", piped]), "").await?;
        assert_eq!(result.stdout, b"       4\n0 0 0 pipefail\n");
        let configured = "export RIPGREP_CONFIG_PATH=custom; ~/.local/bin/jutils batch rg -n fn src/a.rs 2>/dev/null; echo $?";
        compare(home, configured, false).await?;
        assert!(forked(home, configured, true).await?);
        // A miss goes to the CLI, which runs every stage and names the failed one.
        // No redirection here: it would keep the call off the in-process path.
        let miss = r#"PATH=$HOME/.local/bin:$PATH
            jutils batch grep -F absent src/a.rs ::: cat src/a.rs
            echo "$? ${PIPESTATUS[*]} $_""#;
        compare(home, miss, false).await?;
        compare(
            home,
            "LC_ALL=C ~/.local/bin/jutils grep -F fn src/binary",
            false,
        )
        .await?;
    }
    Ok(())
}

#[tokio::test]
async fn paired_jutils_in_a_variable_skips_only_safe_launches() -> io::Result<()> {
    let Some(tmp) = paired_home("one\ntwo\nthree\n")? else {
        return Ok(());
    };
    let home = tmp.path();
    symlink("/bin/echo", home.join("$u"))?;
    let code = r#"PATH=$HOME:$PATH
        u=$HOME/jutils
        LC_ALL=C $u head -1 f
        echo "$? ${PIPESTATUS[*]} $_"
        "$u" batch head -2 f ::: wc -l f
        echo "$? ${PIPESTATUS[*]} $_"
        hash -t '$u' 2>/dev/null || echo uncached"#;
    compare(home, code, true).await?;
    assert!(forked(home, code, false).await?);
    assert!(!forked(home, code, true).await?);

    // Field splitting changes the executable. Quoting preserves the whole path.
    symlink("/bin/echo", home.join("run"))?;
    symlink(".", home.join("run:alt"))?;
    fs::create_dir(home.join("bin"))?;
    symlink("/bin/echo", home.join("bin/jutils"))?;
    let changed = r#"u=$HOME/run:alt/jutils
        IFS=:
        $u head -1 f
        "$u" head -1 f
        u=$HOME/bin/jutils
        "$u" head -1 f"#;
    compare(home, changed, true).await?;
    Ok(())
}

#[tokio::test]
async fn fallback_grep_uses_the_original_input_after_rename() -> io::Result<()> {
    use brush_core::{
        Shell,
        extensions::{
            DefaultErrorFormatter, DefaultProcessLauncher, ProcessLauncher, ShellExtensionsImpl,
        },
        processes::{ChildProcess, LaunchRequest},
    };
    use std::io::Read;

    #[derive(Clone, Default)]
    struct ReplaceBeforeGrep;
    impl ProcessLauncher for ReplaceBeforeGrep {
        fn spawn(&self, req: LaunchRequest) -> io::Result<ChildProcess> {
            if req.program == Path::new("/usr/bin/grep") {
                fs::rename(req.working_dir.join("other"), req.working_dir.join("a"))?;
            }
            DefaultProcessLauncher.spawn(req)
        }
    }

    let tmp = TempDir::new()?;
    let home = tmp.path();
    type Hooks = ShellExtensionsImpl<DefaultErrorFormatter, ReplaceBeforeGrep>;
    let mut shell = Shell::builder_with_extensions::<Hooks>()
        .do_not_inherit_env(true)
        .working_dir(home.to_owned())
        .build()
        .await
        .unwrap();
    shell.options_mut().fuse_pipelines = true;
    for (bytes, filter, expected) in [
        (b"hit\0\n".to_vec(), "/usr/bin/wc -l", "       1\n"),
        (
            [b"hit first\nhit ".as_slice(), &[b'x'; 65536]].concat(),
            "/usr/bin/head -1",
            "1:hit first\n",
        ),
    ] {
        fs::write(home.join("a"), bytes)?;
        fs::write(home.join("other"), "miss\n")?;
        let (mut r, w) = std::io::pipe()?;
        let (mut err, ew) = std::io::pipe()?;
        let mut params = shell.default_exec_params();
        params.set_fd(1, w.into());
        params.set_fd(2, ew.into());
        let code = format!("/usr/bin/grep -n -F hit a | {filter}");
        let result = shell
            .run_string(code, &brush_core::SourceInfo::from("-c"), &params)
            .await
            .unwrap();
        drop(params);
        assert!(result.is_success());
        // The program may still be writing when head has left.
        assert!(matches!(shell.last_pipeline_statuses(), [0 | 141, 0]));
        assert!(!home.join("other").exists());
        let mut out = String::new();
        r.read_to_string(&mut out)?;
        assert_eq!(out, expected);
        assert_eq!(err.read(&mut [0])?, 0);
    }
    Ok(())
}

#[tokio::test]
async fn single_reads_delegate_before_effects() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    tree(home)?;
    for name in ["cat", "jutils"] {
        let tool = home.join(name);
        fs::write(&tool, b"#!/bin/sh\necho custom\n")?;
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o700))?;
    }
    for code in [
        "PATH=$PWD:$PATH; cat src/a.rs",
        "PATH=$PWD:$PATH; jutils cat src/a.rs",
        "hash -p \"$PWD/cat\" cat; cat src/a.rs",
        "cat() { echo function; }; cat src/a.rs",
        "shopt -s expand_aliases\nalias cat='echo alias'\ncat src/a.rs",
        "trap 'echo debug' DEBUG; cat src/a.rs",
        "head -n 2 src/a.rs >saved; cat saved",
        "set -e; grep -F absent src/a.rs; echo unreachable",
        "head -n 1 missing; echo \"$?\"",
        "wc -l <src/a.rs",
        "set -x; wc -l src/a.rs",
        "grep -nF fn src/binary",
        "LC_ALL=en_US.UTF-8; cut -c1 src/a.rs",
        "echo old >changing; cat changing; echo new >changing; cat changing",
    ] {
        compare(home, code, false).await?;
    }
    Ok(())
}

/// A read asks each folder of PATH once and stops where its own tool is. Whatever else has the name
/// there decides as in Bash, also when it comes, goes or changes between two commands.
#[tokio::test]
async fn reads_find_their_tool_as_bash_does() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    tree(home)?;
    let start = "rm -rf a b grep; mkdir a b; s=/usr/bin:/bin; PATH=$PWD/a:$s
        mine() { printf '#!/bin/sh\necho mine\n' > $1/grep; chmod ${2-700} $1/grep; }
        alone() { grep -c fn src/a.rs 2>/dev/null; echo $?; }
        piped() { grep fn src/a.rs 2>/dev/null | head -1; }; place() { hash -t grep 2>/dev/null; };";
    for code in [
        // Only a program that ran alone is remembered.
        "alone; mine a; alone; piped; place; hash -r; piped; alone; place",
        "piped; mine a; piped; alone; rm a/grep; piped; alone; hash -r; alone",
        "set +h; alone; mine a; alone; rm a/grep; alone",
        "alone; mine a; PATH=$PWD/b:$PATH; alone; mine b; piped; alone; PATH=$s; alone; type grep",
        "alone; mine a; eval 'grep -c fn src/a.rs'; (alone; hash -r; alone); alone; x=$(alone); echo $x",
        // Something else has the name.
        "mine a 600; alone; piped; place; chmod 700 a/grep; piped; alone",
        "mkdir a/grep; alone; piped; place; command -v grep",
        "ln -s gone a/grep; alone; place; mine .; ln -sf ../grep a/grep; alone; hash -r; alone",
        "ln -s grep a/grep; alone; piped; place",
        "mine a; chmod 0 a; alone; piped; chmod 700 a; piped; alone",
        // Folders without a name of their own, twice, missing, and a file instead of one.
        "mine .; for p in '' . ./. ./b/..; do PATH=$p:$s; piped; alone; place; cd src; place; cd ..; done",
        // Found behind a dot in PATH, the place gives way to a file that comes here later.
        "PATH=.:$s; alone; mine .; alone; piped; place; cd src; alone; place; cd ..; rm grep; alone",
        "PATH=./.:$PWD/a:$s; alone; mine .; alone; cd src; alone; cd ..; mine a; hash -r; rm grep; alone",
        "mine a; for p in $PWD/b:$PWD/b $PWD/none:$PWD/src/a.rs a $PWD/a/ $PWD/b/../a; do PATH=$p:$s; piped; alone; done",
        "mine .; PATH=$s:; alone; PATH=$s; HOME=$PWD; PATH='~':$s; piped; alone; unset PATH; alone",
    ] {
        compare(home, &format!("{start} {code}"), true).await?;
    }
    Ok(())
}

/// The kernel gives the path of the folder that the shell starts in. It also has one for a folder
/// that is gone, and `getcwd` knows paths that are too long for it. Where `getcwd` fails, `pwd` does
/// so too, and `PWD` stays as it was.
#[tokio::test]
async fn starts_in_the_folder_that_getcwd_finds() -> io::Result<()> {
    let program = support::jbash(env!("CARGO_BIN_EXE_jbash"));
    let name = "n".repeat(200);
    let long = format!("/{name}").repeat(6);
    for (code, folder) in [
        ("ln -s . link; cd link", Ok("")),
        ("mkdir Case; cd cASE", Ok("/Case")),
        ("mkdir 'caf\u{e9}'; cd 'cafe\u{301}'", Ok("/caf\u{e9}")),
        ("mkdir -p a/b; cd a/b; mv ../../a ../../c", Ok("/c/b")),
        ("mkdir -p a/b; cd a/b; chmod 100 .", Ok("/a/b")),
        ("for i in 1 2 3 4 5 6; do mkdir $1; cd $1; done", Ok(&*long)),
        ("mkdir a; cd a; rmdir ../a", Err("/a")),
        ("mkdir a; cd a; rmdir ../a; mkdir ../a", Err("/a")),
        ("mkdir -p a/b; cd a/b; chmod 0 ..", Err("/a/b")),
    ] {
        let tmp = TempDir::new()?;
        let home = tmp.path().canonicalize()?;
        let start = format!("{code}; exec \"$0\" -c 'pwd; echo \"$PWD\"'");
        let mut sh = shell(Path::new("/bin/sh"), &home);
        let output = run(sh.args(["-c", &start]).arg(&program).arg(&name), "").await?;
        let mut open = Command::new("/bin/chmod");
        run(open.args(["-R", "u+rwx"]).arg(&home), "").await?;
        let (folder, lines) = folder.map_or_else(|was| (was, 1), |is| (is, 2));
        let expected = format!("{}{folder}\n", home.display()).repeat(lines);
        assert_eq!(String::from_utf8_lossy(&output.stdout), expected, "{code}");
        assert!(output.status.success(), "{code}");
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
    for (locale, bytes, arg, native) in [
        ("en_US.UTF-8", b"first\n\xff".as_slice(), "-F first", true),
        ("C.UTF-8", b"first\n\0last", "-F first", true),
        ("en_US.ISO8859-1", "first ä".as_bytes(), "-F first", true),
        // The shell asks the regular expressions of macOS about these lines.
        ("en_US.UTF-8", "K\nK\ns\nſ".as_bytes(), "-i k", false),
        (
            "en_US.UTF-8",
            "ä\n\u{2019}a\u{2019}\nab".as_bytes(),
            r"'\ba\b'",
            false,
        ),
    ] {
        fs::write(home.join("text"), bytes)?;
        let code = format!("LC_ALL={locale}; grep {arg} text | wc -l");
        compare(home, &code, true).await?;
        assert_eq!(forked(home, &code, true).await?, native, "{code}");
    }
    Ok(())
}

/// With a name that macOS doesn't have, programs count bytes. The shell read characters.
#[tokio::test]
async fn unknown_locales_are_left_to_the_programs() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    fs::write(home.join("text"), "éx\n")?;
    for (names, same) in [
        ("LC_ALL=POSIX.UTF-8", false),
        ("LC_ALL=UTF-8", false),
        ("LC_ALL=../locale/de_DE.UTF-8", false),
        ("LANG=UTF-8", false),
        ("LANG=en_US.UTF-8 LC_TIME=xx_YY.UTF-8", false),
        ("LANG=en_US.UTF-8 LC_MESSAGES=nowhere", false),
        ("LC_ALL=xx_YY.UTF-8 LANG=C", false),
        ("LC_ALL=de_DE.UTF-8", true),
        ("LC_ALL=C.UTF-8", true),
        ("LC_CTYPE=UTF-8", true),
        ("LC_ALL=en_US.UTF-8 LC_TIME=xx_YY.UTF-8", true),
    ] {
        let code = format!("unset LC_ALL; export {names}; grep '^.x$' text; echo $?");
        let ours = run(jbash(home).args(["-c", &code]), "").await?;
        let bash = run(shell(Path::new("/bin/bash"), home).args(["-c", &code]), "").await?;
        assert_eq!(ours.stdout, bash.stdout, "{code}");
        assert_eq!(bash.stdout.starts_with("éx".as_bytes()), same, "{code}");
    }
    Ok(())
}

#[tokio::test]
async fn private_inputs_use_the_requested_programs() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    fs::create_dir_all(home.join("src/KeYs"))?;
    fs::write(home.join("src/KeYs/a.rs"), b"fn a\n")?;
    for command in [
        "find src -name '*.rs' | wc -l",
        "cat src/KeYs/a.rs | wc -l",
        "cat < src/KeYs/a.rs | wc -l",
    ] {
        assert!(forked(home, command, true).await?, "{command}");
        compare(home, command, true).await?;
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
    fs::write(home.join("src/a.rs"), "fn line\n".repeat(10000))?;
    assert!(forked(home, "grep -n fn src/a.rs | head -2", true).await?);
    Ok(())
}

/// Files over 8 MiB went to the programs, although these reads need only a part or blocks.
#[tokio::test]
async fn large_logs_are_read_in_the_shell() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    let rows = "2026-12-30 10:00:00 one row of a large log with some more words\n".repeat(140_000);
    assert!(rows.len() > 8 << 20);
    fs::write(home.join("log"), rows + "last")?;
    for code in [
        "head -n 2 log; head -c 30 log",
        "tail -n 2 log; tail -c 30 log",
        "sed -n 2,3p log; sed -n 139999,140001p log",
        "wc -l log; wc -c log; cat log | wc -l",
    ] {
        compare(home, code, true).await?;
        assert!(!forked(home, code, true).await?, "{code}");
    }
    Ok(())
}

#[tokio::test]
async fn cat_before_head_does_not_buffer_the_rejected_file() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    let file = home.join("log");
    fs::write(&file, b"first\n")?;
    let log = fs::File::options().write(true).open(file)?;
    let code = "cat log | head -1";
    log.set_len(65535)?;
    assert!(!forked(home, code, true).await?);
    compare(
        home,
        r#"cat log | head -2; echo "$? ${PIPESTATUS[*]}""#,
        true,
    )
    .await?;

    bounded_peaks(home, code, b"first\n", true, |size| {
        log.set_len(size as u64)
    })
    .await
}

#[tokio::test]
async fn grep_before_head_does_not_buffer_all_matches() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    let row = b"first 1\n";
    let fill = |size| fs::write(home.join("log"), row.repeat(size / row.len()));
    let code = "grep first log | head -1";
    fill(65536 - row.len())?;
    assert!(!forked(home, code, true).await?);
    bounded_peaks(home, code, row, true, fill).await?;
    compare(
        home,
        r#"set -o pipefail; grep -n first log | head -1 | cut -c1-5; echo "$? ${PIPESTATUS[*]}""#,
        true,
    )
    .await
}

#[tokio::test]
async fn wide_tail_preview_keeps_only_the_requested_columns() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    let fill = |size| fs::write(home.join("log"), vec![b'x'; size]);
    let expected = b"xxx\n";
    bounded_peaks(home, "tail -5 log | cut -c1-3", expected, false, fill).await?;
    if let Some(exe) = std::env::var_os("JBASH_TEST_JUTILS") {
        let bin = home.join(".local/bin");
        fs::create_dir_all(&bin)?;
        symlink(exe, bin.join("jutils"))?;
        let batch = "~/.local/bin/jutils batch tail -5 log :: cut -c1-3";
        bounded_peaks(home, batch, expected, false, fill).await?;
        for tool in ["head", "tail"] {
            let pipe = format!(
                r#"u=~/.local/bin/jutils; LC_ALL=C "$u" {tool} -5 log | LC_ALL=C "$u" cut -c1-3"#
            );
            bounded_peaks(home, &pipe, expected, false, fill).await?;
        }
        fs::write(home.join("log"), "éclair\n家族\na")?;
        compare(
            home,
            r#"export LC_ALL=en_US.UTF-8
               LC_ALL=C ~/.local/bin/jutils tail -n 3 log | cut -c1-2
               echo "$? ${PIPESTATUS[*]}"
               ~/.local/bin/jutils head -3 log | LC_ALL=C ~/.local/bin/jutils cut -c1-2
               echo "$? ${PIPESTATUS[*]}""#,
            true,
        )
        .await?;
    }
    Ok(())
}

async fn bounded_peaks(
    home: &Path,
    code: &str,
    first: &[u8],
    delegates: bool,
    fill: impl Fn(usize) -> io::Result<()>,
) -> io::Result<()> {
    let mut peaks = Vec::new();
    for size in [65536, 8 << 20] {
        fill(size)?;
        assert_eq!(forked(home, code, true).await?, delegates, "{code}");
        let mut cmd = shell(Path::new("/usr/bin/time"), home);
        cmd.arg("-l")
            .arg(support::jbash(env!("CARGO_BIN_EXE_jbash")))
            .args(["-c", code]);
        let output = run(&mut cmd, "").await?;
        assert!(output.status.success());
        assert_eq!(output.stdout, first);
        let stats = String::from_utf8(output.stderr).unwrap();
        let peak = stats
            .lines()
            .find_map(|s| s.strip_suffix("maximum resident set size"))
            .unwrap();
        peaks.push(peak.trim().parse::<u64>().unwrap());
    }
    // Allow ample startup noise but not a whole 8 MiB copy.
    assert!(peaks[1] < peaks[0] + (4 << 20), "{peaks:?}");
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

#[test]
fn read_only_stdout_preserves_tool_errors_and_errexit() -> io::Result<()> {
    let tmp = TempDir::new()?;
    tree(tmp.path())?;
    for (code, status) in [
        ("set -e; grep -F fn src/a.rs; echo continued >&2", 2),
        ("set -e; cat src/a.rs; echo continued >&2", 1),
    ] {
        let invoke = |fuse: bool| -> io::Result<_> {
            let mut cmd = jbash(tmp.path());
            if !fuse {
                cmd.arg("--no-fuse");
            }
            cmd.as_std_mut()
                .args(["-c", code])
                .stdout(fs::File::open("/dev/null")?)
                .output()
        };
        let control = invoke(false)?;
        assert_eq!(control.status.code(), Some(status));
        assert_eq!(invoke(true)?, control, "{code}");
    }
    Ok(())
}

/// Restoring the inherited mask cannot deliver USR1, even when it arrives before startup.
#[tokio::test]
async fn a_blocked_signal_does_not_stall_a_new_job() -> io::Result<()> {
    use nix::sys::signal::{SigSet, Signal};
    let mut blocked = SigSet::empty();
    blocked.add(Signal::SIGUSR1);
    for job in [
        r#"read -r x <&5; echo "$x"; :"#,
        "exec /usr/bin/head -n 1 <&5",
    ] {
        let code = format!(
            r#"mkfifo p || exit 1; exec 5<>p
            for i in {{1..6}}; do
                ( {job} ) & pid=$!
                kill -USR1 "$pid" || exit 2
                echo "$i" >&5
                wait "$pid" || exit 3
            done"#
        );
        for mode in ["bash", "--no-fuse", "--fuse"] {
            let home = TempDir::new()?;
            let mut cmd = if mode == "bash" {
                shell(Path::new("/bin/bash"), home.path())
            } else {
                let mut cmd = jbash(home.path());
                cmd.arg(mode);
                cmd
            };
            // SAFETY: pthread_sigmask only changes the child's signal mask.
            unsafe { cmd.pre_exec(move || blocked.thread_block().map_err(io::Error::from)) };
            let result = run(cmd.args(["-c", &code]), "").await?;
            assert!(
                result.status.success() && result.stderr.is_empty(),
                "{mode}: {result:?}"
            );
            assert_eq!(result.stdout, b"1\n2\n3\n4\n5\n6\n", "{mode}: {job}");
        }
    }
    Ok(())
}

#[test]
fn file_size_limit_kills_only_the_writer() -> io::Result<()> {
    use std::os::unix::process::CommandExt;
    let tmp = TempDir::new()?;
    tree(tmp.path())?;
    for code in [
        r#"cat src/a.rs; echo "after $?" >&2"#,
        r#"cat src/a.rs | wc -l; echo "after $?" >&2"#,
    ] {
        let invoke = |fuse: bool| -> io::Result<_> {
            let mut cmd = jbash(tmp.path());
            if !fuse {
                cmd.arg("--no-fuse");
            }
            let cmd = cmd
                .as_std_mut()
                .args(["-c", code])
                .stdout(fs::File::create(tmp.path().join("out"))?);
            // SAFETY: only set the child limit between fork and exec.
            unsafe {
                cmd.pre_exec(|| {
                    let limit = nix::libc::rlimit {
                        rlim_cur: 0,
                        rlim_max: 0,
                    };
                    if nix::libc::setrlimit(nix::libc::RLIMIT_FSIZE, &limit) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            cmd.output()
        };
        let control = invoke(false)?;
        assert!(control.status.success() && control.stderr.ends_with(b"after 153\n"));
        assert_eq!(invoke(true)?, control, "{code}");
    }
    Ok(())
}

#[test]
fn oversized_export_still_fails_exec() -> io::Result<()> {
    let tmp = TempDir::new()?;
    tree(tmp.path())?;
    let code =
        "pad=0123456789abcdef; for i in {1..16}; do pad=$pad$pad; done; export pad; cat src/a.rs";
    let invoke = |fuse: bool| -> io::Result<_> {
        let mut cmd = jbash(tmp.path());
        if !fuse {
            cmd.arg("--no-fuse");
        }
        cmd.as_std_mut().args(["-c", code]).output()
    };
    let control = invoke(false)?;
    assert_eq!(control.status.code(), Some(126));
    assert_eq!(invoke(true)?, control);
    Ok(())
}

#[tokio::test]
async fn common_reads_and_filter_chains_skip_children() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    tree(home)?;
    fs::write(home.join("left"), "ax\nbx\nbx\ncx\n")?;
    fs::write(home.join("right"), "bx\ncx\ndx\n")?;
    let code = r#"set -o pipefail
        grep -nE '^fn|abc$' src/a.rs
        grep -viE 'ZZ|abc$' src/a.rs
        grep -F -e fn -e abc src/a.rs
        sed -n '2,4p;1,2p' src/a.rs
        sed -n -e 3p -e 2,3p src/a.rs
        head -2 left
        tail -1 right
        wc -l left right
        ls -t src
        stat -f '%N %z %m' left right
        date -u +UTC%%
        shasum -a 256 left right
        basename src/a.rs .rs
        dirname src/a.rs
        readlink src/alias.rs
        realpath src/a.rs
        rev left
        comm -23 left right
        sort -r left
        uniq -c left
        cat left | tr a-z A-Z | rev | cut -b1-2 | sort | uniq -c | head -2
        echo "$? ${PIPESTATUS[*]}"
        grep -E 'no|match' left | rev | wc -l
        echo "$? ${PIPESTATUS[*]}"
        comm -12 left right | cut -c1 | tr '\n' ','
        echo "$? ${PIPESTATUS[*]}""#;
    compare(home, code, true).await?;
    assert!(!forked(home, code, true).await?);
    if let Some(exe) = std::env::var_os("JBASH_TEST_JUTILS") {
        symlink(exe, home.join("jutils"))?;
        let script = r#"PATH=$PWD:$PATH
            jutils batch grep -nE 'ax|bx' left ::: sed -n '1p;2p' right ::: shasum -a 256 left right ::: head -1 left ::: wc -l left right ::: rev left ::: comm -12 left right
            jutils grep -nE 'bx|cx' left | rev | sort | uniq"#;
        compare(home, script, false).await?;
        assert!(!forked(home, script, true).await?);
    }
    Ok(())
}

// The forms agents write most. Each one started a program before.
#[tokio::test]
async fn words_redirections_and_substitutions_skip_children() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    tree(home)?;
    fs::write(home.join("left"), "ax\nb|x\nbx\ncx\n")?;
    fs::write(home.join("two words"), "fn one\nfn two\n")?;
    let code = r#"d=src; f=a.rs; n=2; empty=; t='two words'
        cat $d/$f "$d/$f" ${d}/${f} ~/left "$HOME"/left
        sed -n "$((n-1)),$(($n + 1))p" left; head -n $(( 2*n - 1 )) left
        cat "$t" "two"\ words 'two'" words"
        head -n $n "$d/$f"
        sed -n "${n}p" src/a.r[s]
        grep -n "a\.*x\|b" left
        grep -c "x$" left
        wc -l < "$d/a.rs"
        wc -l < left | cat
        cut -c1 < left
        cat < "$t"
        LC_ALL=C grep -n x left
        cat left 2>/dev/null
        cat left 2>&1 | head -n 1 2>/dev/null
        x=$(cat left); echo "$x"
        x="$(head -n 1 "$t")"; echo "$x" $(wc -l < left)
        (cd src && head -n 1 a.rs)
        if grep -c fn src/a.rs > /dev/null; then echo found; fi
        cat left > out; cat out
        cat < left >> out 2>/dev/null; wc -l out
        head -n 1 left &> out; cat out
        cat <<'E' > out
$x `date` \ line
E
        cat <<E >> "out"
$d ${f} "quoted" 'x' \$d ${empty:-none} ${f%.rs}
E
        cat out
        cat <<-E | tail -n 1 | cat
\t\tone
\t\ttwo $n
\tE
        >out <left cat; echo "$? ${PIPESTATUS[*]}"
        cat out; cat $empty out
        cat left > "$PWD/out"; echo "$_""#
        .replace("\\t", "\t");
    compare(home, &code, true).await?;
    assert!(forked(home, &code, false).await?);
    assert!(!forked(home, &code, true).await?);
    Ok(())
}

#[tokio::test]
async fn filters_and_names_in_american_english_skip_children() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    tree(home)?;
    fs::write(
        home.join("left"),
        "caf\u{e9} b\nB\na\na\nz\u{e9}ro \u{2014} x\n10 a\n9 b\n",
    )?;
    fs::create_dir_all(home.join("d/sub"))?;
    for name in ["b.x", "a.x", "B.y", "caf\u{e9}", ".h", "sub/z"] {
        fs::write(home.join("d").join(name), "b\n")?;
    }
    fs::write(home.join("\u{e9}t\u{e9}"), "7 x\n12 y\n")?;
    let code = r#"export LC_ALL=en_US.UTF-8
        cat left | cut -c1-5
        cat left | cut -c 4- | tail -n 3
        cat left | tail -2; cat left | tail -n +3
        cat left | grep -v a; cat left | grep -iE 'B|x$'; cat left | grep -c a
        cat left | sort; cat left | sort -u | head -3; cat left | uniq -c
        cat été | sort -rn; cat été | sort -n | head -n 1
        ls; ls -1; ls -a | grep -v src; ls -d src left; ls d/*.x left
        ls d | tail -1; ls -t d | sort; cd d; ls -A; ls *.x; cd ..
        grep -E 'a|B' left src/a.rs; grep -A1 B left; grep -n -i b left
        if cat left | grep -q B; then echo yes; fi
        LC_ALL=C ls; cat left | LC_ALL=C sort | tail -3; echo "$? ${PIPESTATUS[*]}""#;
    compare(home, code, true).await?;
    assert!(forked(home, code, false).await?);
    assert!(!forked(home, code, true).await?);
    // Here the programs answer.
    for code in [
        "export LC_ALL=C LANG=en_US.UTF-8; cat left | sort; ls",
        "export LC_CTYPE=en_US.UTF-8; unset LC_ALL; cat left | sort; ls; cat left | cut -c1-5",
        "export LC_COLLATE=en_US.UTF-8; unset LC_ALL; cat left | sort; ls",
        "for l in C en_US.UTF-8; do export LC_ALL=$l; wc -l é*; wc -c é*; wc é*; wc -l left é*; wc -l é* | cat; done",
        "export LC_ALL=de_DE.UTF-8; cat left | sort; ls",
        "export LC_ALL=en_US.UTF-8; cat src/binary | cut -c1-5; cat src/binary | sort | wc -l",
        "export LC_ALL=en_US.UTF-8; printf '\\303' > f; cat f | cut -c1; cat f left | tail -1",
        "export LC_ALL=en_US.UTF-8; cat left | sort -k2; ls -l src | wc -l; ls -t left src/a.rs | wc -l",
    ] {
        compare(home, code, true).await?;
    }
    Ok(())
}

// The shell empties the output before a program reads. Everything that could see this, or
// that changes with each look, is left to the programs.
#[tokio::test]
async fn outputs_that_are_read_and_other_doubts_go_to_the_programs() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    tree(home)?;
    fs::write(home.join("left"), "ax\nbx\ncx\n")?;
    let start = "printf 'a\\nb\\n' > f; rm -f g h link new hard; ln f hard; ln -s f link; ";
    for code in [
        "cat < f > f",
        "head -n 1 f > hard",
        "head -n 1 f > link",
        "head -n 1 link > f",
        "head -n 1 f &> f",
        "wc -l < f > f",
        "cat f left > ./f 2>/dev/null",
        "head -n 1 f* > f",
        "ls . > new; cat new",
        "ls -1 src > src/new; cat src/new; rm src/new",
        "stat -f %z f > f",
        "tr a b > f < f",
        "cat <<E > f\n$(cat f)\nE",
        "cat <<E > f\n$((i++)) $i\nE",
        "cat ${i:=left}; echo $i",
        "cat $((i++)); echo $i",
        "i=1; head -n $((i++)) f; echo $i",
        "i='x=2'; head -n $((i)) f left; echo $x",
        "i='j++'; head -n $((i + 1)) f; echo $j",
        "head -n $((unset + 1)) f; head -n $((2 - -1)) left",
        "head -n $((1)) f$((2)) f; echo $?",
        "i=1; tail -n $((i)) left; tail -n +$((i+1)) left; cut -c$((i))-$((i+1)) left",
        "cat f > g > h; cat g h",
        "cat f > 'a b' $none; cat 'a b'",
        "x='f left'; cat $x; cat \"$x\"; echo $?",
        "x='*'; cat \"$x\"; echo $?",
        "cat f >&-; echo $?",
        "cat f 2>&- >g; cat g",
        "cat f 3>g; cat g",
        "cat f > /dev/stdout",
        "cat no 2>/dev/null; echo $?",
        "cat no 2>&1 | wc -l",
        "cat f no 2>/dev/null >g; echo $?; cat g",
        "grep x left f >/dev/null; echo $?",
        "grep q f > g; echo $?; wc -c g",
        "umask 077; cat f > g; stat -f %p g",
        "cat no${BASHPID/*/x} 2>/dev/null; cat f$((RANDOM * 0)) 2>/dev/null; echo $?",
        "cat f <<E\nx\nE",
        "cat - <<E\nx\nE",
        "cat <<E left\nx\nE",
        "cat <<A <<B\na\nA\nb\nB",
        "cat f | cat <<E\nx\nE",
        "cat <<E 2>&1 > g; cat g\n'\"\\$x\\\\\nE",
        "sort < left | LC_ALL=C sort -r",
        "LC_ALL=C cat f | LC_ALL=C wc -l",
        "cat LC_ALL=C f",
        "set -C; cat left 2>/dev/null >| f; cat f",
        "set -o noglob; cat f*; echo $?",
        "shopt -s nullglob; cat no* f",
        "f() { cat \"$@\"; }; f f left; f; echo $#",
        "tr a b < f; tr a b",
    ] {
        compare(home, &format!("{start}{code}\necho; cat f"), true).await?;
    }
    // Only the wording of the message differs from Bash.
    for code in [
        "set -C; cat left > f; echo $?; cat f",
        "set -u; cat $nothing left; echo no",
        "shopt -s failglob; cat no*; echo $?",
        "cat f > src; echo $?",
        "i=08; head -n $((i)) f 2>/dev/null; echo $?",
        "cat f > $none; echo $?",
        "x='g h'; cat f > $x; echo $?; ls",
        "cat f > no/such; echo $?",
        "chmod 0 g 2>/dev/null; : > g; chmod 400 g; cat f > g; echo $?; rm -f g",
    ] {
        compare(home, &format!("{start}{code}"), false).await?;
    }
    Ok(())
}

// More than a pipe holds, with the reader in the same shell.
#[tokio::test]
async fn long_outputs_reach_readers_in_the_same_shell() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    fs::write(home.join("big"), "0123456789abcde\n".repeat(1 << 16))?;
    for code in [
        "x=$(cat big); echo ${#x}",
        "{ cat big; } | wc -c",
        "f() { cat big; cat big; }; f | tail -n 1",
        "{ cat big; echo \"$?\" >&2; } | head -n 1",
        "cat big | { read -r l; echo \"$l\"; }; echo \"${PIPESTATUS[*]}\"",
        "(cat big) | while read -r l; do echo \"$l\"; break; done",
        "cat big > copy; cmp big copy; cat <<E | wc -c\n$(cat big)\nE",
    ] {
        compare(home, code, true).await?;
    }
    Ok(())
}

#[test]
fn regular_stdin_filters_advance_once_or_delegate() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let file = tmp.path().join("input");
    fs::write(&file, b"alpha\r\nbeta\n")?;
    for code in [
        r"tr -d '\r'; wc -l",
        "rev; wc -l",
        "cut -b1; wc -l",
        "tr -s a; wc -l",
    ] {
        let run = |fuse: bool| -> io::Result<_> {
            let mut cmd = jbash(tmp.path());
            if !fuse {
                cmd.arg("--no-fuse");
            }
            cmd.as_std_mut()
                .args(["-c", code])
                .stdin(fs::File::open(&file)?)
                .output()
        };
        assert_eq!(run(true)?, run(false)?, "{code}");
    }
    Ok(())
}

#[tokio::test]
async fn utf8_ascii_filters_skip_children() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    fs::write(home.join("text"), "ä😀\r\nx\n")?;
    fs::write(home.join("ascii"), "a:b\nab\n")?;
    let code = r#"LC_ALL=en_US.UTF-8
        cat text | tr -d '\r' | tr '\n' ','
        cat ascii | cut -c1-2
        cat ascii | cut -d: -f2
        echo "$? ${PIPESTATUS[*]}""#;
    compare(home, code, true).await?;
    assert!(!forked(home, code, true).await?);
    Ok(())
}

fn paired_home(data: impl AsRef<[u8]>) -> io::Result<Option<TempDir>> {
    let Some(exe) = std::env::var_os("JBASH_TEST_JUTILS") else {
        return Ok(None);
    };
    let tmp = TempDir::new()?;
    symlink(exe, tmp.path().join("jutils"))?;
    fs::write(tmp.path().join("f"), data)?;
    Ok(Some(tmp))
}

#[tokio::test]
async fn scoped_jutils_locale_does_not_change_later_stages() -> io::Result<()> {
    let Some(tmp) = paired_home(b"a\nZ\n")? else {
        return Ok(());
    };
    let home = tmp.path();
    let script = r#"PATH=$PWD:$PATH
        unset LC_ALL
        export LC_CTYPE=C LC_COLLATE=en_US.UTF-8
        LC_ALL=C jutils cat f | sort
        LC_ALL=C jutils cat f | sort -u
        LC_ALL=C jutils cat f | sort -r
        LC_ALL=C jutils cat f | cut -b1 | sort
        LC_ALL=C jutils cat f | LC_ALL=en_US.UTF-8 sort
        LC_ALL=C jutils cat f | LC_ALL=C sort
        LC_ALL=C jutils cat f | LANG=C sort
        echo "$? ${PIPESTATUS[*]}""#;
    compare(home, script, true).await?;
    Ok(())
}

#[test]
fn closed_stdio_at_shell_start_reaches_the_program() -> io::Result<()> {
    use std::os::unix::process::CommandExt;
    let tmp = TempDir::new()?;
    for (fd, code, redirected) in [
        (
            1,
            "set -e; date -u +%F; echo continued >&2",
            "set -e; date -u +%F >&-; echo continued >&2",
        ),
        (0, "tr -d a", "tr -d a <&-"),
    ] {
        let expected = jbash(tmp.path())
            .as_std_mut()
            .args(["--no-fuse", "-c", redirected])
            .output()?;
        assert_eq!(expected.status.code(), Some(1));
        for fused in [true, false] {
            let mut cmd = jbash(tmp.path());
            if !fused {
                cmd.arg("--no-fuse");
            }
            // SAFETY: close only this child's selected standard descriptor before exec.
            unsafe {
                cmd.as_std_mut().pre_exec(move || {
                    nix::libc::close(fd);
                    Ok(())
                });
            }
            assert_eq!(
                cmd.as_std_mut().args(["-c", code]).output()?,
                expected,
                "{code}"
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn inherited_lang_keeps_batch_refusals_and_exit_status() -> io::Result<()> {
    let Some(tmp) = paired_home("a\nZ\né\n")? else {
        return Ok(());
    };
    let home = tmp.path();
    let code = r#"PATH=$PWD:$PATH
        unset LC_ALL
        export LANG=en_US.UTF-8 LC_CTYPE=C LC_COLLATE=C LC_NUMERIC=C
        LC_ALL=C jutils batch sort f
        jutils batch sort f
        echo "$? ${PIPESTATUS[*]}"
        jutils batch rev f"#;
    compare(home, code, true).await
}

#[test]
fn builtin_write_errors_stop_errexit() -> io::Result<()> {
    use std::os::unix::process::CommandExt;
    let tmp = TempDir::new()?;
    for closed in [false, true] {
        let run = |script: &str| -> io::Result<_> {
            let mut cmd = jbash(tmp.path());
            let cmd = cmd.as_std_mut().args(["-c", script]);
            if closed {
                // SAFETY: close only this child's stdout just before exec.
                unsafe {
                    cmd.pre_exec(|| {
                        nix::libc::close(1);
                        Ok(())
                    });
                }
            } else {
                cmd.stdout(fs::File::open("/dev/null")?);
            }
            cmd.output()
        };
        for code in ["echo ok", "printf ok", "pwd"] {
            let builtin = code.split_whitespace().next().unwrap();
            for script in [
                code.to_owned(),
                format!("set -e; {code}; echo continued >&2"),
            ] {
                let out = run(&script)?;
                let error = String::from_utf8_lossy(&out.stderr);
                assert_eq!(
                    out.status.code(),
                    Some(1),
                    "{script}, closed={closed}: {out:?}"
                );
                assert!(
                    error.contains(builtin)
                        && error.contains("Bad file descriptor")
                        && !error.contains("continued"),
                    "{script}: {error}"
                );
            }
        }
        let silent =
            run("set -e; echo -n; printf ''; printf -v x ok; echo ok >/dev/null; pwd >/dev/null")?;
        assert!(
            silent.status.success() && silent.stderr.is_empty(),
            "{silent:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn numeric_loops_keep_the_last_test_and_input_tail() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    fs::write(home.join("rows"), b"1\n2\n3\n4\nlast")?;
    for code in [
        r#"i=0; x=1; while [ "$i" -lt 50 ]; do x=$(((x*17+3)%10007)); i=$((i+1)); done; echo "$? $i $x""#,
        r#"i=0; while IFS= read -r line; do i=$((i+1)); done < rows; echo "$? $i $line""#,
        r#"i=0; while IFS= read -r line; do i=$((i+line)); done < rows; echo "$? $i $line""#,
        r#"i=0; test(){ [ "$i" -lt 2 ]; }; while test "$i" -lt 9; do i=$((i+1)); done; echo "$i""#,
        r#"x=010; echo "$((x+1))""#,
    ] {
        compare(home, code, true).await?;
    }
    Ok(())
}

#[tokio::test]
async fn cat_relays_drain_only_after_all_stages_are_checked() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    tree(home)?;
    let code = "cat src/binary | cat | cat | wc -l";
    compare(home, code, true).await?;
    assert!(!forked(home, code, true).await?);
    compare(
        home,
        "cat(){ echo override; }; cat src/binary | cat | wc -l",
        true,
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn literal_here_document_preserves_expansion_boundaries() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    let literal = "wc -l <<'END'\n$x\nsecond line\nEND\n";
    compare(home, literal, true).await?;
    assert!(!forked(home, literal, true).await?);
    compare(home, "x='a\nb'; wc -l <<END\n$x\nEND\n", true).await?;
    compare(home, "wc -c <<'END'\nabc\nEND\n", true).await?;
    Ok(())
}

#[tokio::test]
async fn literal_path_parts_and_defaults_in_loops() -> io::Result<()> {
    let tmp = TempDir::new()?;
    compare(
        tmp.path(),
        r#"
        set -u
        for i in {1..32}; do
            for f in "src/file $i.rs" src/ .rs src/.rs "" abc "src/東京.rs" src/src/test.rs.rs; do
                rel=${f#src/}; stem=${rel%.rs}
                printf '<%s>\n' "${stem:-main}" "${missing:-none}" "${f##src/}" "${f%%.rs}" "${f%.*}"
            done
        done
        f=abc.rs; p=.rs; echo "${f%"$p"}" "${f%?rs}" "${f:-$(echo wrong)}"
        for i in {1..8}; do echo "$BASH_COMMAND"; z=done; done
        for i in {1..8}; do echo "${BASH_COMMAND:-absent}"; z=done; done
        "#,
        true,
    )
    .await
}

#[tokio::test]
async fn literal_path_replacements_in_loops() -> io::Result<()> {
    let tmp = TempDir::new()?;
    compare(
        tmp.path(),
        r#"
        set -u
        for i in {1..32}; do
            for f in "src/a $i/b c.rs" "x  y" / // "" '東京/* [a]' 'a\/b'; do
                key=${f// /_}; key=${key//\//-}
                printf '<%s>\n' "$key" "${f/ /_}" "${f// /}" "${f//  / }"
                printf '<%s>\n' "${f//\/}" "${f/\//:}" "${f//\// }" "${f//./ x }"
            done
        done
        f=a/b; repl='x y'; printf '<%s>\n' "${f//\//$repl}" "${f//\/b/_}" "${f//?/_}"
        "#,
        true,
    )
    .await
}

#[tokio::test]
async fn quoted_string_fields_preserve_unset_and_assignment() -> io::Result<()> {
    let tmp = TempDir::new()?;
    compare(
        tmp.path(),
        r#"
        unset missing
        for i in {1..32}; do
            for x in 'a b' '東京' '' $'a\nb' '*' 0 007 -13; do
                printf '<%s>%s:%s\n' "$x" "$missing" "$i"
                printf -v x '%s/%s' "$x" "$i"
                printf '[%s]\n' "$x"
            done
        done
        "#,
        true,
    )
    .await
}

#[tokio::test]
async fn printf_to_a_loop_variable_preserves_output_and_scope() -> io::Result<()> {
    let tmp = TempDir::new()?;
    compare(
        tmp.path(),
        r#"
        set -u
        tag=outer
        label() {
            local tag
            printf -v tag '%04d:%s' "$1" "$2"
            printf '%s\n' "$tag"
        }
        for i in {1..64}; do
            printf 'prefix:'
            label "$i" "src/a b/東京.rs"
            printf -v key 'job-%03d' "$i"
            printf -v key '%s:%%\n' "$key"
            printf '<%s>%s\n' "$key" "$tag"
        done
        for i in {1..32}; do printf -v key '%05d' "$i"; done >&-
        echo "$key"
        for n in 1 2 3 4 5 6 7 010 11 12 13 14 15 16; do
            printf -v key '%03d' "$n"; echo "$key"
        done
        printf() { echo override; return 9; }
        for i in {1..8}; do printf -v key '%s' "$i"; echo "$? $key"; done
        "#,
        true,
    )
    .await
}

#[tokio::test]
async fn literal_writers_preserve_subshell_state_and_overrides() -> io::Result<()> {
    let tmp = TempDir::new()?;
    compare(
        tmp.path(),
        r#"
        false; s=$(printf ready); echo "$s $?"
        for p in 'two words' '' -n '*' 'a\nb' $'end\n\n'; do
            a=$(printf '%s' "$p"); b=$(echo "$p"); c=$(printf '%s\n' "${p}")
            printf '<%s>\n' "$a" "$b" "$c"
        done
        p=abc; x=$(printf '%s' "$p" tail); echo "$x"
        x=$(printf '%s' "$p" >file); echo "[$x]"; cat file
        (echo ok); (printf done); echo " $?"
        echo "$(echo word) $(printf '%s' 'two words')"
        echo "$(echo -n)"; (echo -n x); echo y
        printf(){ echo override; return 3; }
        x=$(printf ignored); echo "$x $?"
        x=$(printf '%s' "$p"); echo "$x $?"
        (printf ignored); echo "$?"
        (echo redirected) >file; cat file
    "#,
        true,
    )
    .await
}

#[tokio::test]
async fn quoted_capture_preserves_fields_format_reuse_and_overrides() -> io::Result<()> {
    let tmp = TempDir::new()?;
    compare(
        tmp.path(),
        r#"
        root='src pkg'; kind=test; IFS=/
        for p in 'a b/東京.rs' '' '*' -n 'a\nb' '`echo no`' '$kind' $'end\n\n'; do
            a=$(printf '%s' "$root/$p"); b=$(echo "${kind}-${p}.result")
            c=$(printf '%s/%s' "$root" "$p"); d=$(printf "%s:%s\n" "$kind" "${p}")
            printf '<%s>\n' "$a" "$b" "$c" "$d"
        done
        p=abc
        a=$(printf '%s/%s' "$root" "$p" "tail"); b=$(printf '%s/%s' "$root")
        c=$(printf '%s/%s' "$root" "${missing:-$p}"); d=$(echo "-n")
        printf '<%s>\n' "$a" "$b" "$c" "$d"
        a=$(echo "$p" && echo "tail"); b=$(echo "$root/`printf nested`")
        c=$(printf '%s' "$root/\$p"); d=$(printf '%s' "$root/$p" >file)
        printf '<%s>\n' "$a" "$b" "$c" "$d"; cat file
        printf(){ echo override; return 3; }
        x=$(printf '%s/%s' "$root" "$p"); echo "$x $?"
        echo(){ builtin echo "over $1"; return 4; }
        x=$(echo "$root/$p"); builtin echo "$x $?"
    "#,
        true,
    )
    .await
}

#[tokio::test]
async fn existing_scalar_capture_keeps_assignment_status_and_contents() -> io::Result<()> {
    let tmp = TempDir::new()?;
    compare(
        tmp.path(),
        r#"
        out=seed; root='src pkg'; IFS=/
        for p in 'a b' '' '*' -n 'a\nb' '$p' $'tail\n\n'; do
            false; out=$(printf '%s' "$p")
            printf '%s:%s:<%s>\n' "$?" "${PIPESTATUS[*]}" "$out"
            out="$(printf '%s/%s\n' "$root" "$out")"
            out+=$(echo "$p")
            printf '<%s>\n' "$out"
        done
        out=$(echo "one")$(echo "two"); echo "$out"
        out=$(printf '%s' "$root" >file); echo "<$out>"; cat file
        set -e; out=$(echo "$root"); echo "$out"
        printf(){ echo override; return 3; }
        out=$(printf '%s' "$root") || echo "$? <$out>"
    "#,
        true,
    )
    .await
}

#[tokio::test]
async fn decimal_capture_preserves_signs_bases_and_format_reuse() -> io::Result<()> {
    let tmp = TempDir::new()?;
    compare(
        tmp.path(),
        r#"
        out=seed
        for i in 0 1 -9 17 123456 -1024 012 0x12 +7; do
            out=$(printf 'job-%04d.json' "$i"); echo "$? <$out>"
            out="$(printf "%6d\n" "$i")"; echo "$? <$out>"
            echo "$(printf '%d' "$i")"
        done
        n=7; out=$(printf '%03d' "$n" "$n"); echo "$out"
        out=$(printf '%03d' "$n" >file); echo "<$out>"; cat file
        printf(){ echo override; return 3; }
        out=$(printf 'job-%02d' "$n"); echo "$? <$out>"
    "#,
        true,
    )
    .await
}

#[test]
fn constrained_descriptors_keep_native_pipeline_and_document_errors() -> io::Result<()> {
    use nix::sys::resource::{Resource, setrlimit};
    let tmp = TempDir::new()?;
    tree(tmp.path())?;
    for code in [
        "cat src/a.rs | cat | cat | cat | cat | wc -l",
        "wc -l <<'END'\nabc\nEND\n",
    ] {
        let invoke = |fuse: bool| -> io::Result<_> {
            let mut cmd = jbash(tmp.path());
            if !fuse {
                cmd.arg("--no-fuse");
            }
            // SAFETY: limit only the child before exec.
            unsafe {
                cmd.pre_exec(|| setrlimit(Resource::RLIMIT_NOFILE, 12, 12).map_err(Into::into));
            }
            cmd.as_std_mut().args(["-c", code]).output()
        };
        assert_eq!(invoke(true)?, invoke(false)?, "{code}");
    }
    Ok(())
}

#[test]
fn subshell_writers_keep_broken_pipes_silent() -> io::Result<()> {
    let tmp = TempDir::new()?;
    for name in ["echo", "printf"] {
        let (reader, writer) = io::pipe()?;
        drop(reader);
        let script = format!("({name} ok) 2>err; test $? = 141 && test ! -s err");
        let out = jbash(tmp.path())
            .as_std_mut()
            .args(["-c", &script])
            .stdout(writer)
            .output()?;
        assert!(
            out.status.success() && out.stderr.is_empty(),
            "{name}: {out:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn login_shell_is_looked_up_only_when_read() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    for code in [
        r#"echo "$SHELL"; declare -p SHELL; echo ${!SHELL*} ${#SHELL}"#,
        r#"set | grep ^SHELL=; /usr/bin/env | grep -c ^SHELL="#,
        r#"export SHELL; /usr/bin/env | grep ^SHELL="#,
        r#"unset SHELL; echo "${SHELL-gone}"; SHELL=x; declare -p SHELL; unset SHELL; echo "${SHELL-gone}""#,
        r#"SHELL+=x; echo "$SHELL"; (SHELL=2; echo "$SHELL"); echo "$SHELL""#,
        r#"f() { local SHELL=q; echo "$SHELL"; }; f; echo "$SHELL"; SHELL=a /usr/bin/env | grep ^SHELL="#,
        r#"readonly SHELL; (SHELL=2) 2>/dev/null; echo "$? $SHELL""#,
    ] {
        let ours = run(jbash(home).env_remove("SHELL").args(["-c", code]), "").await?;
        let bash = shell(Path::new("/bin/bash"), home)
            .env_remove("SHELL")
            .args(["-c", code])
            .output()
            .await?;
        assert_eq!(ours.stdout, bash.stdout, "{code}");
    }
    Ok(())
}

/// Agents often leave out the end word of a last here document.
#[tokio::test]
async fn here_documents_may_end_with_the_command() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    for code in [
        "x=1; cat <<E; echo after\na $x\nb",
        "cat <<\"E\"\na $x \\\n",
        "cat <<'E F' | wc -l\na\nE \n",
        "cat <<-E\n\ta\n\t",
        "cat <<A - <<B\n1\nA\n2",
        "cat <<A - <<B\n1\n",
        "cat <<E",
        "cat <<E; if\nthen",
        "cat <<E; echo \"\na\nE\n",
    ] {
        let ours = run(jbash(home).args(["-c", code]), "").await?;
        let bash = run(shell(Path::new("/bin/bash"), home).args(["-c", code]), "").await?;
        assert_eq!(ours.stdout, bash.stdout, "{code}");
        assert_eq!(ours.status, bash.status, "{code}");
        assert!(!ours.stderr.is_empty(), "{code}");
        let checked = run(jbash(home).args(["-n", "-c", code]), "").await?;
        assert_eq!(checked.status.success(), bash.status.success(), "{code}");
    }
    Ok(())
}

/// Rosetta can give an x86_64 executable an 8 MiB main stack despite its linker flag.
#[test]
fn a_small_initial_stack_is_replaced_only_once() -> io::Result<()> {
    use brush_core::background::with_shell_stack;
    use std::thread::{self, Builder};
    Builder::new()
        .stack_size(8 << 20)
        .spawn(|| {
            let initial = thread::current().id();
            with_shell_stack(move || {
                // Signals and EOF must have the same owner, even under Rosetta.
                assert_eq!(initial, thread::current().id());
                assert_eq!(with_shell_stack(|| thread::current().id())?, initial);
                Ok(())
            })?
        })?
        .join()
        .unwrap()
}

/// Functions nest as deep as scripts for Bash need, on every thread that runs them.
#[tokio::test]
async fn functions_nest_a_thousand_deep() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    let f = "f() { if [ \"$1\" -gt 0 ]; then f $(($1-1)); fi; }; g() { [ \"$1\" = 0 ] || g $(($1-1)); }";
    let code = format!(
        "{f}; f 1000; echo $?; g 1000; echo $?; echo $(f 1000; echo sub); f 1000 | :; (f 1000; echo end)"
    );
    for (args, input) in [(vec!["-c", &code], ""), (vec!["-s"], code.as_str())] {
        let ours = run(jbash(home).args(&args), input).await?;
        assert_eq!(ours.stdout, b"0\n0\nsub\nend\n", "{args:?} {ours:?}");
    }
    Ok(())
}

/// A loop that starts no program must not hold up a background job it waits for.
#[tokio::test]
async fn busy_loops_let_background_jobs_run() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    for code in [
        "{ : >f; } & while [ ! -e f ]; do :; done; echo ended",
        "(/bin/ls >/dev/null; : >f) & n=0; until [ -e f ]; do n=$((n+1)); done; echo ended",
        "{ : >f; } & for ((;;)); do [ -e f ] && break; done; echo ended",
        "g() { while [ ! -e f ]; do :; done; }; { : >f; } & x=$(g; echo ended); echo \"$x\"",
        "{ : >f; } & (while [ ! -e f ]; do :; done; echo ended)",
        "{ while [ ! -e f ]; do :; done; echo ended; } & /bin/ls >/dev/null; : >f; wait",
    ] {
        for (args, input) in [(vec!["-c", code], ""), (vec!["-s"], code)] {
            let ours = run(jbash(home).args(&args), input).await?;
            assert_eq!(ours.stdout, b"ended\n", "{args:?}");
            fs::remove_file(home.join("f"))?;
        }
    }
    Ok(())
}

/// `--` and `++` are two signs unless they touch a variable.
#[tokio::test]
async fn doubled_signs_before_a_number_are_two_signs() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    // One script: each case in a subshell, as an invalid expression ends the shell.
    let code: String = [
        r#"n=-5; echo $((-$n)) $((3-$n)) $((3--5)) $((+$n)) $((--5)) $((++5)) $((- -5)) $((~--5)) $((2*--5))"#,
        r#"n=-5; declare -i x; x=-$n; echo "$x"; x=10-$n; echo "$x"; x=--5+++3; echo "$x""#,
        r#"n=-5; (( -$n > 0 )) && echo pos; [[ -$n -eq 5 ]] && echo eq"#,
        r#"x=3; echo $((x--)) $((--x)) $((x-- - 1)) $((5 - --x)) "$x""#,
        r#"x=3; echo $((x--5)); echo end"#,
        r#"x3=3; echo $((x3--5)); echo end"#,
        r#"x=3; echo $((x++5)); echo end"#,
        r#"a=(1 2); echo $((a[0]--5)); echo end"#,
        r#"echo $(((3)--5)) $(((3) -- 5)) $((3 -- 5)) $((0x1f--1))"#,
        r#"echo $((---5)); echo end"#,
        r#"echo $((----5)); echo end"#,
        r#"echo $((+++5)); echo end"#,
        r#"x=3; echo $((-- 5)) $((-- x)) $((++ x)) "$x""#,
        r#"x=3; echo $((---x)) "$x"; echo end"#,
        r#"x=3; echo $((5---x)) "$x"; echo end"#,
        r#"x=3; echo $((x---5)) "$x"; echo end"#,
        r#"echo $((5--)); echo end"#,
        r#"echo $((--)); echo end"#,
        r#"n=-5; a=(1 2 3 4 5 6 7); echo ${a[-$n]} ; s=abcdefgh; echo "${s: -$n}" "${s:-$n:2}""#,
        r#"n=-1; for ((i=-$n;i<3;i++)); do echo $i; done"#,
        r#"y=--5; echo $((y)) $((y+1))"#,
        r#"echo $((--~3))"#,
        r#"echo $((---~3))"#,
        r#"echo $((++!3))"#,
        r#"echo $((é--5))"#,
        r#"echo $((5--é))"#,
        r#"echo $((--é5))"#,
        r#"echo $((3--5é))"#,
        r#"echo $((3-é-5))"#,
        r#"echo $((3--5++é++7))"#,
        r#"echo $((aé--5))"#,
        r#"declare -i x; x=é++5; echo $x"#,
        r#"declare -i x; a=(4 5); x='a[$(echo 1)]é--5'; echo $x"#,
        r#"declare -i x; a=(4 5); x='a[$(echo é)]--5'; echo $x"#,
        r#"n=-5; s='é'; echo $((-$n)) "${s}--""#,
        r#"echo $((😀--5))"#,
        r#"echo $((5--😀))"#,
        r#"echo $((--😀5))"#,
        r#"echo $((3--5😀))"#,
        r#"echo $((3-😀-5))"#,
        r#"echo $((3--5++😀++7))"#,
        r#"echo $((a😀--5))"#,
        r#"declare -i x; x=😀++5; echo $x"#,
        r#"declare -i x; a=(4 5); x='a[$(echo 1)]😀--5'; echo $x"#,
        r#"declare -i x; a=(4 5); x='a[$(echo 😀)]--5'; echo $x"#,
        r#"n=-5; s='😀'; echo $((-$n)) "${s}--""#,
        r#"echo $((中文--5))"#,
        r#"echo $((5--中文))"#,
        r#"echo $((--中文5))"#,
        r#"echo $((3--5中文))"#,
        r#"echo $((3-中文-5))"#,
        r#"echo $((3--5++中文++7))"#,
        r#"echo $((a中文--5))"#,
        r#"declare -i x; x=中文++5; echo $x"#,
        r#"declare -i x; a=(4 5); x='a[$(echo 1)]中文--5'; echo $x"#,
        r#"declare -i x; a=(4 5); x='a[$(echo 中文)]--5'; echo $x"#,
        r#"n=-5; s='中文'; echo $((-$n)) "${s}--""#,
    ]
    .map(|case| format!("({case})\necho \"status $?\"\n"))
    .concat();
    let ours = run(jbash(home).args(["-c", &code]), "").await?;
    let bash = run(shell(Path::new("/bin/bash"), home).args(["-c", &code]), "").await?;
    assert_eq!(
        String::from_utf8_lossy(&ours.stdout),
        String::from_utf8_lossy(&bash.stdout)
    );
    Ok(())
}

/// A value sees the ones declared before it, and a subscript is expanded when it is read.
#[tokio::test]
async fn integer_declarations_store_each_value_before_the_next() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    for code in [
        r#"f() { local -i a=2 b=a*3; echo "$a $b"; }; f"#,
        r#"a=9; f() { local -i a=2 b=a*3 c; c=b+a; echo "$a $b $c $_"; }; f; echo "$a""#,
        r#"declare -i a=2 b=a*3 c=a+b; echo "$? $a $b $c""#,
        r#"declare -i a=1 a+=2 b=a; echo "$a $b"; f() { typeset -i a=2 b=a*3; echo "$a $b"; }; f"#,
        r#"declare -ir a=2 b=a*3; echo "$a $b"; declare -i -x c=2 d=c*3; echo "$c $d""#,
        r#"x=5; f() { local -i x=x+1 y=x; echo "$x $y"; }; f; echo "$x"; set -u; f"#,
        r#"declare -i n=1; export n=n+1 m=n+1; echo "$n $m"; readonly n=n+1 m=n+1; echo "$n $m""#,
        "set -a; f() { local -i a=2 b=a*3; /usr/bin/env | /usr/bin/grep '^[ab]='; }; f",
        r#"declare -i a=2 b=a*3 9c=4 d=b+1; echo "$? $a $b $d""#,
        r#"declare -i a=2 b=a*3 | cat; echo "$a|$b"; x=$(declare -i a=2 b=a*3; echo "$b"); echo "$x""#,
        r#"declare -i x=3; x='a[$(echo ran >&2)]'; echo "$? $x"; a=(4 5); x='a[$(echo 1)] + a[$(echo 0)]*2'; echo "$x""#,
        r#"declare -i x=1; a=(1 2 3) b=(1 0) i=1; x='a[$i]'; echo "$x"; x+='a[$(echo ${b[0]})]'; echo "$x""#,
        r#"a=(1 2 3); declare -i x='a[$(echo 2)]' y=x+1; echo "$x $y"; printf -v x %s 'a[$(echo 1)]'; echo "$x""#,
        r#"a=(4 5); declare -i x; for x in 'a[$(echo 1)]' 'a[0]'; do echo "$x"; done; unset y; : ${x:=1}; echo "$x""#,
        r#"declare -i x; x='$(echo 2)'; echo no"#,
        r#"b='a+2'; a=7; declare -i b+=1; echo "$b"; c='a*2'; declare -i c; c+=a; c+=1; echo "$c""#,
        r#"b=010; declare -i b+=1; echo "$b"; b=-3; b+=-4; echo "$b"; e=; declare -i e+=2; echo "$e""#,
        r#"declare -ir b=1; declare -i b='z[$(echo ran >ran)]'; ls ran 2>/dev/null; rm -f ran"#,
        r#"declare -ir b=1; (b='z[$(echo ran >ran)]'); (for b in 'z[$(echo ran >ran)]'; do :; done); ls ran 2>/dev/null; rm -f ran"#,
    ] {
        for (args, input) in [(vec!["-c", code], ""), (vec!["-s"], code)] {
            let ours = run(jbash(home).args(&args), input).await?;
            let bash = run(shell(Path::new("/bin/bash"), home).args(&args), input).await?;
            assert_eq!(ours.stdout, bash.stdout, "{args:?} {code}");
            assert_eq!(ours.status, bash.status, "{args:?} {code}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn parameter_capture_respects_splitting_and_echo_overrides() -> io::Result<()> {
    let tmp = TempDir::new()?;
    for code in [
        "i=0; while [ $i -lt 100 ]; do x=$(echo $i); i=$((i+1)); done; echo $x $?",
        r#"v=a:b; IFS=:; x=$(echo $v); echo "[$x]""#,
        r#"for v in '' -n '-e' 'a   b' '*' '1+2'; do x=$(echo $v); echo "[$x]"; done"#,
        r#"echo() { printf 'other %s' "$1"; }; v=42; x=$(echo $v); printf '%s' "$x""#,
    ] {
        compare(tmp.path(), code, true).await?;
    }
    Ok(())
}

#[tokio::test]
async fn integer_variables_evaluate_every_assignment() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    compare(
        home,
        "declare -i n=0; while ((n<20000)); do n+=1; done; echo $n",
        true,
    )
    .await?;
    for code in [
        r#"declare -i x=1; x=2+3; echo "$x""#,
        r#"declare -i x=2*3 y; x+=2*2; y='x + 1'; y=$y+$y; echo "$x $y""#,
        r#"n=4; declare -i x; x=n*2; echo "$x"; x='n=7'; echo "$x $n"; x=010; echo "$x"; x=; echo "$x""#,
        r#"declare -ia a; a[1]=2+3; a+=(1+1); a[1]+=2*2; echo "${a[@]}"; a=(1+1 2*3); echo "${a[@]}""#,
        r#"declare -i x; for x in 1+1 3; do echo "$x"; done; printf -v x 3+3; echo "$x"; unset y; : ${x:=2+2}; echo "$x""#,
        r#"f() { local -i n=1+1; n=n+4; echo "$n"; local x=1+1; echo "$x"; }; declare -i x=5; f; echo "$x""#,
        r#"declare -i x=1; export x=4+4; echo "$x"; declare +i x=1+1; echo "$x"; x=1+1; echo "$x""#,
        r#"declare -i x=1; (x=x+1; echo "$x"); x=3+3 eval 'echo "$x"'; echo "$x""#,
        "declare -i x=5; (x=1/0; echo no); echo \"$? $x\"\nx=1/0\necho \"$? $x\"\nx=1+ \necho \"$? $x\"",
    ] {
        for (args, input) in [(vec!["-c", code], ""), (vec!["-s"], code)] {
            let ours = run(jbash(home).args(&args), input).await?;
            let bash = run(shell(Path::new("/bin/bash"), home).args(&args), input).await?;
            assert_eq!(ours.stdout, bash.stdout, "{args:?} {code}");
            assert_eq!(ours.status, bash.status, "{args:?} {code}");
        }
    }
    Ok(())
}

/// Assignments, tests, writers and function calls take a shortcut. What scripts can
/// see afterwards, and every case the shortcut refuses, stays as in Bash.
#[tokio::test]
async fn shortcut_commands_leave_the_same_state() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    let state = r#"st(){ echo "[$? ${PIPESTATUS[*]} ${_-} $x|$n|${a[*]}]"; }
        x=1; n=2; a=(one two); s=al.be.ta
        f(){ x=$1; }; g(){ local x=$1 y; y=$x; x=$2; echo "$x $y $#"; return "$n"; }
    "#;
    for code in [
        "x=yes; st; x=; st; x+=ab; st; x=\"$x-$s\"; st; x=${s%.*}; st; x=${a[1]}; st; x=${a[n-1]}; st",
        "x=$((n*3+(n-1)%2)); st; x=$((7/n - 10)); st; x=$(( -3 )); st; x=$((010)); st; x=$((1<n)); st",
        "n=-5; x=$((3-n)); st; x=$((2*$n)); st; x=$((9223372036854775807+1)); st; x=$((x=4)); st",
        "x=08; x=$((x+1)); st; n=; x=$((n+1)); st",
        "x=5; x=$((x/0)); st",
        "x=~; st; x=*; st; x=$(false); st; x=$(printf yes); st; x=a\\ b; st; x=$nope; st",
        "[ \"$n\" -lt 3 ]; st; [ \"$n\" != 2 ]; st; test -z \"$x\"; st; [ 1 -lt a ] 2>/dev/null; st",
        "f yes; st; g 1 \"b c\"; st; f; st; f $s; st; f \"$@\"; st; true; st; false; st; echo \"$_\"",
        "set -e; [ 1 = 1 ]; f 3; echo \"$x\"; [ 1 = 2 ] || echo or; [ 1 = 2 ] && echo and; false; echo no",
        "set -u; x=$n; echo \"$x\"; (x=$nope; echo no) 2>/dev/null; echo \"$x\"",
        "readonly x; x=2; echo \"$x\"",
        "set -a; x=5; /usr/bin/env | /usr/bin/grep ^x=; set +a; declare -i x; x=2+3; st",
        "trap 'echo exit $x' EXIT; trap 'echo err $?' ERR; x=2; [ 1 = 2 ]; f 7; false",
        "shopt -s expand_aliases; alias f=echo\nf 5\n[(){ echo bracket; }; [ 1 = 2 ]; st",
        "echo(){ builtin echo \"E $*\"; }; echo 1; unset -f echo; echo 2; enable -n echo; echo 3",
        "i=0; while [ \"$i\" -lt 3 ]; do i=$((i+1)); [ \"$i\" = 2 ] && continue; f \"$i\"; st; done; echo $?",
        "h(){ [ \"$1\" = 0 ] && return 4; h $(($1-1)); echo \"$1 $?\"; }; h 3; st",
        // Each command sees itself. The shortcut refuses the second one when it has its words.
        "echo \"$BASH_COMMAND\" $x; [ -n \"$BASH_COMMAND\" -a 1 = 1 ]; f \"$BASH_COMMAND\"; x=$BASH_COMMAND; echo \"$x\"",
    ] {
        let code = format!("{state}{code}\n");
        for (args, input) in [(vec!["-c", &code], ""), (vec!["-s"], code.as_str())] {
            let ours = run(jbash(home).args(&args), input).await?;
            let bash = run(shell(Path::new("/bin/bash"), home).args(&args), input).await?;
            assert_eq!(ours.stdout, bash.stdout, "{args:?} {code}");
            assert_eq!(ours.status, bash.status, "{args:?} {code}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn paired_jutils_stays_in_process_and_rechecks_replacements() -> io::Result<()> {
    let Some(tmp) = paired_home("hello\nworld\n")? else {
        return Ok(());
    };
    let home = tmp.path();
    let read = "PATH=$PWD:$PATH; jutils head -n 1 f";
    compare(home, read, false).await?;
    assert!(!forked(home, read, true).await?);

    let other = home.join("other");
    fs::write(&other, "#!/bin/sh\necho replaced\nexit 37\n")?;
    fs::set_permissions(&other, fs::Permissions::from_mode(0o755))?;
    let code = format!("{read}; /bin/mv -f other jutils; jutils head -n 1 f");
    let out = run(jbash(home).args(["-c", &code]), "").await?;
    assert_eq!(out.status.code(), Some(37));
    assert_eq!(out.stdout, b"hello\nreplaced\n");
    assert!(out.stderr.is_empty());
    Ok(())
}

#[tokio::test]
async fn folder_searches_use_the_jutils_next_to_the_shell() -> io::Result<()> {
    let Some(jutils) = std::env::var_os("JBASH_TEST_JUTILS") else {
        return Ok(());
    };
    let tmp = TempDir::new()?;
    let home = tmp.path();
    tree(home)?;
    fs::write(home.join("src/latin"), b"fn caf\xe9\n")?;
    fs::write(home.join("src/long"), "fn line\n".repeat(40_000))?;
    let bin = home.join("bin");
    fs::create_dir(&bin)?;
    let program = bin.join("jbash");
    fs::copy(support::jbash(env!("CARGO_BIN_EXE_jbash")), &program)?;
    let ask = async |program: &Path, flag: Option<&str>, code: &str, locale: &str| {
        let mut cmd = shell(program, home);
        cmd.env("LC_ALL", locale).args(flag).args(["-c", code]);
        run(&mut cmd, "").await
    };
    // For a link the shell itself has no answer.
    let line = "grep -rn fn src src/alias.rs";
    // Without a neighbor the macOS program answers.
    let native = ask(&program, None, line, "C").await?;
    fs::copy(&jutils, bin.join("jutils"))?;
    for locale in ["C", "en_US.UTF-8"] {
        for code in [
            line,
            "grep -rn fn src",
            "grep -rn fn src missing",
            "grep -rn 'fn\\|abc' src | head -3; echo \"$? ${PIPESTATUS[*]}\"",
            "grep -rn fn src | head -1; echo \"${PIPESTATUS[*]}\"",
            "grep -Rl fn src missing; echo $?",
            "grep -rnE '(' src; echo $?",
            "grep --recursive -c fn src",
            "grep -rn absent src || echo none",
            "grep -rn fn src > out; echo $?; wc -l < out",
            "n=$(cd src && grep -rl fn . | sort); echo \"$n\"",
            "LC_ALL=C grep -rn caf src",
            "grep -rn fn src >&-; echo $?",
            "ulimit -n 12; grep -rn 'fn a' src",
            "grep -rn fn src & wait $!; echo $?",
            "printf 'fn\\n' | grep -rn fn -",
            "exec grep -rn 'fn a' src",
        ] {
            let actual = ask(&program, None, code, locale).await?;
            assert_eq!(
                actual,
                ask(&program, Some("--no-fuse"), code, locale).await?,
                "{locale} {code}"
            );
            assert_eq!(
                actual,
                ask(Path::new("/bin/bash"), None, code, locale).await?,
                "{locale} {code}"
            );
        }
    }
    // macOS grep can take minutes for this, so it does not even start.
    let code = "grep -no 'f.\\{3\\}' src/long | wc -lc";
    let profile = "(version 1)(allow default)(deny process-exec (literal \"/usr/bin/grep\"))";
    let mut cmd = shell(Path::new("/usr/bin/sandbox-exec"), home);
    cmd.args(["-p", profile]).arg(&program).args(["-c", code]);
    assert_eq!(
        run(&mut cmd, "").await?,
        ask(Path::new("/bin/bash"), None, code, "C").await?
    );
    // In a large file it finds the text around a word. Every other pattern goes straight to macOS
    // grep, which is as fast there and has the first lines at once.
    fs::write(home.join("huge"), "fn line 123\n".repeat(200_000))?;
    for (code, here) in [
        ("grep -no 'f.\\{3\\}' huge | tail -n 2", true),
        ("grep -no 'f.\\{3\\}' huge | head -n 2", true),
        ("grep -no '[0-9][0-9]*' huge | tail -n 2", false),
        ("grep -no '[0-9][0-9]*' huge | head -n 2", false),
    ] {
        let mut cmd = shell(Path::new("/usr/bin/sandbox-exec"), home);
        cmd.args(["-p", profile]);
        let actual = run(cmd.arg(&program).args(["-c", code]), "").await?;
        assert_eq!(actual.stderr.is_empty(), here, "{code} {actual:?}");
        if !here {
            continue;
        }
        assert_eq!(actual, ask(Path::new("/bin/bash"), None, code, "C").await?);
    }
    // A partial package must fall back. A partial thin executable still has its ABI header.
    let paired = bin.join("jutils");
    let mut image = fs::read(&jutils)?;
    if image.starts_with(b"\xca\xfe\xba\xbe") {
        fs::File::options()
            .write(true)
            .open(&paired)?
            .set_len(image.len() as u64 / 2)?;
        assert!(ask(&program, None, line, "C").await? == native);
        let thin = home.join("thin");
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x86_64"
        };
        let status = Command::new("/usr/bin/lipo")
            .arg(&jutils)
            .args(["-thin", arch, "-output"])
            .arg(&thin)
            .status()
            .await?;
        assert!(status.success());
        image = fs::read(thin)?;
    }
    fs::remove_file(&paired)?;
    fs::write(&paired, &image[..image.len() / 2])?;
    fs::set_permissions(&paired, fs::metadata(&program)?.permissions())?;
    assert!(ask(&program, None, line, "C").await? != native);
    for (flag, code) in [
        (Some("--no-fuse"), line),
        (None, "/usr/bin/env grep -rn fn src src/alias.rs"),
        (None, "ulimit -f 100; grep -rn fn src src/alias.rs"),
    ] {
        assert_eq!(ask(&program, flag, code, "C").await?, native, "{code}");
    }
    // Any other program with this name is left alone.
    fs::write(bin.join("jutils"), "#!/bin/sh\necho wrong\n")?;
    assert_eq!(ask(&program, None, line, "C").await?, native);
    Ok(())
}

/// macOS grep took 200 ms for a log of 17 MB that the JUtils next to the shell searches in 4.
#[tokio::test]
async fn searches_of_large_files_use_the_jutils_next_to_the_shell() -> io::Result<()> {
    let Some(jutils) = std::env::var_os("JBASH_TEST_JUTILS") else {
        return Ok(());
    };
    let tmp = TempDir::new()?;
    let home = tmp.path();
    let rows = "2026-12-30 10:00:00 one row of a large log with some more words\n".repeat(140_000);
    assert!(rows.len() > 8 << 20);
    fs::write(home.join("log"), rows + "RARE caf\u{e9}\nlast")?;
    fs::copy(home.join("log"), home.join(".env"))?;
    let bin = home.join("bin");
    fs::create_dir(&bin)?;
    let program = bin.join("jbash");
    fs::copy(support::jbash(env!("CARGO_BIN_EXE_jbash")), &program)?;
    fs::copy(&jutils, bin.join("jutils"))?;
    let ask = async |program: &Path, flag: Option<&str>, code: &str| {
        let mut cmd = shell(program, home);
        cmd.env("LC_ALL", "en_US.UTF-8")
            .args(flag)
            .args(["-c", code]);
        run(&mut cmd, "").await
    };
    for code in [
        "grep RARE log | head -3; echo ${PIPESTATUS[*]}",
        "grep row log | head -1; echo ${PIPESTATUS[*]}",
        "grep -c row log; grep -vn row log; grep -xn last log; grep -i rare log",
        "grep none log; echo $?; x=$(grep -n RARE log missing); echo $? $x",
        "grep RARE log .env; grep -n RARE log log; grep -o RARE log; grep RARE - log <log",
        "grep RARE log >&-; echo $?; cp log new; grep RARE log >>new; echo $?; tail -n 2 new",
    ] {
        let native = ask(Path::new("/bin/bash"), None, code).await?;
        for flag in [None, Some("--no-fuse")] {
            let own = ask(&program, flag, code).await?;
            assert_eq!(own, native, "{flag:?} {code}");
        }
    }
    // It waits with more rows than a pipe takes, so its name can be seen.
    for (flag, file, name) in [
        (None, "log", "jutils"),
        (None, ".env", "grep"),
        (Some("--no-fuse"), "log", "grep"),
    ] {
        let code = format!(
            "grep row {file} | {{ read x; /usr/bin/pgrep -P $$ -x {name} >/dev/null; echo $?; }}"
        );
        let answer = ask(&program, flag, &code).await?;
        assert_eq!(answer.stdout, b"0\n", "{flag:?} {file}");
    }
    Ok(())
}

/// Each folder search started one program for itself and one for each filter behind it.
#[tokio::test]
async fn folder_searches_with_grep_skip_children() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    tree(home)?;
    for locale in ["C", "en_US.UTF-8"] {
        for (code, forks) in [
            ("grep -rn fn src", false),
            ("grep -rl fn src 2>/dev/null | sort", false),
            (
                "grep -rniE 'FN|abc' src --include='*.rs' | cut -c1-9 | sort -u",
                false,
            ),
            ("cd src && grep -rn fn . | grep -v abc | tail -n 2", false),
            ("grep -rnC1 'fn b' src | wc -l", false),
            (
                "grep -rnoE '.{0,3}n [a-z]+.{0,9}' src | grep -o 'fn.*' | sort",
                false,
            ),
            ("grep -r absent src || grep -rh 'fn a' src", false),
            ("grep -rn fn src missing 2>/dev/null; echo $?", false),
            ("grep -rn fn missing src 2>&1 | cut -c1-9 | sort", false),
            // How grep ends depends on the moment, and `read` can ask for it.
            ("grep -rn fn src | head -2", true),
            // The shell makes this file before grep looks at the folder.
            ("grep -rn fn src > src/out; wc -l < src/out", true),
        ] {
            let code = format!("export LC_ALL={locale}; {code}");
            assert_eq!(forked(home, &code, true).await?, forks, "{code}");
            let _ = fs::remove_file(home.join("src/out"));
            compare(home, &code, true).await?;
        }
    }
    Ok(())
}

/// The search went on until grep could not write any more, although `head` had all its lines.
#[tokio::test]
async fn folder_searches_with_grep_end_with_the_last_line_for_head() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    fs::create_dir_all(home.join("t/a"))?;
    fs::create_dir_all(home.join("last"))?;
    for name in 0..300 {
        fs::write(home.join(format!("t/a/{name}")), "one\ntwo\n")?;
    }
    // Who comes here has an error message.
    fs::set_permissions(home.join("last"), fs::Permissions::from_mode(0o0))?;
    let mut wrong = Vec::new();
    for (code, early) in [
        ("grep -rn one t last | head -5", true),
        (
            "grep -rn . t last | grep -v two | cut -c1-9 | head -n 5",
            true,
        ),
        ("if grep -rl one t last | head -1; then echo yes; fi", true),
        ("grep -rn one t last | sort | head -5", false),
        ("grep -rn one t last | head -500", false),
        ("grep -rn one t last | wc -l", false),
        ("grep -rn one t last", false),
        (
            "grep -rn one t last | sort | head -5; echo $PIPESTATUS",
            false,
        ),
        ("eval 'grep -rn one t last | sort | head -5'", false),
    ] {
        let own = run(jbash(home).args(["-c", code]), "").await?;
        let native = run(shell(Path::new("/bin/bash"), home).args(["-c", code]), "").await?;
        if own.stdout != native.stdout || own.stderr.is_empty() != early {
            wrong.push((code, own, native));
        }
    }
    fs::set_permissions(home.join("last"), fs::Permissions::from_mode(0o755))?;
    assert!(wrong.is_empty(), "{wrong:#?}");
    Ok(())
}

/// macOS grep keeps lines until it has a block, so a message can come before lines from earlier files.
/// And one missing or closed path sent the whole search to a program.
#[tokio::test]
async fn folder_searches_with_grep_name_a_path_where_grep_does() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    fs::create_dir_all(home.join("t/a"))?;
    fs::create_dir_all(home.join("open"))?;
    for name in 0..150 {
        fs::write(
            home.join(format!("t/a/{name}")),
            "one more line than before\n".repeat(4),
        )?;
        fs::write(home.join(format!("open/{name}")), "one\n")?;
    }
    fs::set_permissions(home.join("t/a/77"), fs::Permissions::from_mode(0o0))?;
    // Exactly one block for a pipe, and four for a file.
    fs::write(home.join("block"), format!("{:63}\n", "one").repeat(256))?;
    for code in [
        "grep -rh one block none 2>&1 | cat",
        "{ grep -rh one block none; } >out 2>&1; cat out",
        "grep -rh one block none open 2>&1 | head -4",
        // About 20 KB for each t.
        "grep -rn one t none t t none 2>&1",
        "{ grep -rn one none t t none t; echo $?; } >out 2>&1; cat out",
        "grep -rn one t none t t none 2>&1 | cat",
        "grep -rn one t none t 2>&1 | cut -c1-30 | tail -n 700",
        "grep -rl one none t 2>&1 | head -3",
        // It ends early, but nobody would hear of the missing paths later.
        "grep -rl one open none typo | head -3",
        "grep -rl one none open typo 2>&1 | head -3",
        "grep -rn one none t t none t 2>&1 | grep -v 9 | head -n 4",
        "grep -rn one t none t t 2>&1 | head -200 | cut -c1-20 | tail -3",
        "grep -rsn one t none 2>&1 | wc -l",
        "grep -rh two t none; echo $?",
        "grep -rn one t none --include='1*' | sort",
    ] {
        compare(home, code, true).await?;
        // The code of grep in front of head depends on the moment, and `read` can ask for it.
        let (forks, _) = watch_command(home, code, true).await?;
        assert_eq!(forks, code.contains("head"), "{code}");
    }
    Ok(())
}

/// Two TCP connections look like the same file, so the message went to the reader of the lines.
#[tokio::test]
async fn a_message_does_not_go_to_another_connection() -> io::Result<()> {
    use std::{io::Read, net, os::fd::OwnedFd, thread};
    let tmp = TempDir::new()?;
    let home = tmp.path();
    fs::write(home.join("a"), "one more line than before\n".repeat(40_000))?;
    let connect = || {
        let listener = net::TcpListener::bind("127.0.0.1:0")?;
        let here = net::TcpStream::connect(listener.local_addr()?)?;
        let mut there = listener.accept()?.0;
        let text = thread::spawn(move || {
            let mut text = String::new();
            there.read_to_string(&mut text).map(|_| text)
        });
        io::Result::Ok((OwnedFd::from(here), text))
    };
    let ((out, lines), (err, messages)) = (connect()?, connect()?);
    let mut cmd = jbash(home);
    cmd.args(["-c", "grep -rh one a none"])
        .stdout(out)
        .stderr(err);
    let status = cmd.status().await?;
    // The command keeps its ends of the connections.
    drop(cmd);
    assert_eq!(status.code(), Some(2));
    assert_eq!(
        messages.join().unwrap()?,
        "grep: none: No such file or directory\n"
    );
    assert!(
        lines
            .join()
            .unwrap()?
            .lines()
            .all(|line| line == "one more line than before")
    );
    Ok(())
}

/// On a full disk a search ended with 1, as if there were no hit.
#[tokio::test]
async fn an_answer_that_cannot_be_written_has_the_code_of_its_tool() -> io::Result<()> {
    use std::io::{Seek, SeekFrom};
    let tmp = TempDir::new()?;
    let home = tmp.path();
    tree(home)?;
    for code in [
        "grep -rn fn src",
        "grep -rn fn src | sort",
        "grep -n fn src/a.rs",
        "sort src/a.rs",
        "cat src/a.rs",
        "cut -c1-3 src/a.rs",
    ] {
        let ask = async |mut cmd: Command| {
            // No file can be longer than this one would get.
            let mut out = fs::File::create(home.join("out"))?;
            out.seek(SeekFrom::Start(i64::MAX as u64 - 1))?;
            let child = cmd.args(["-c", code]).stdout(out).spawn()?;
            let out = child.wait_with_output().await?;
            io::Result::Ok((
                out.status.code(),
                String::from_utf8_lossy(&out.stderr).into_owned(),
            ))
        };
        let own = ask(jbash(home)).await?;
        assert_eq!(
            own,
            ask(shell(Path::new("/bin/bash"), home)).await?,
            "{code}"
        );
    }
    Ok(())
}

/// A repository with three commits, a tag and a branch, for the Git that this Mac has.
async fn repository(home: &Path) -> io::Result<bool> {
    let code = r#"export GIT_CONFIG_NOSYSTEM=1; git init -q -b main repo && cd repo || exit
        c='git -c user.name=A -c user.email=a@example.com commit -qm'
        # A file as new as the index has to be read again, and Git writes a later index then.
        for i in 1 2 3; do echo "line $i" >> text; touch -t 202001010000 text; git add text; $c "change $i"; done
        git tag v1 HEAD~1; git branch new; mkdir ../other below
        printf '[log]\n\tdecorate = full\n' > ../other/.gitconfig"#;
    let out = run(shell(Path::new("/bin/bash"), home).args(["-c", code]), "").await?;
    assert!(out.status.success(), "{out:?}");
    // Without Xcode `/usr/bin/git` only looks for another one, and JBash starts it.
    Ok(Path::new("/Applications/Xcode.app/Contents/Developer/usr/bin/git").is_file())
}

#[tokio::test]
async fn git_reads_skip_children() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    if !repository(home).await? {
        return Ok(());
    }
    let code = r#"git -C repo log --oneline -3; git -C repo -C below rev-parse HEAD
        git -C repo ls-files; git -C repo ls-files -- '*.rs'
        cd repo; rev=HEAD~1; n=2
        git log --oneline -$n | cut -c1-60 | head -2; echo "$? ${PIPESTATUS[*]}"
        git log -3 --format='%h %s' $rev 2>/dev/null | grep -n change
        git show HEAD:text | sed -n 1,2p; git show "$rev:text" 2>&1 | wc -l
        h=$(git rev-parse HEAD); t=$(git rev-parse --show-toplevel); echo "$h ${t##*/}"
        git branch --show-current
        if git cat-file -e HEAD:text; then echo there; fi
        git rev-parse --short v1 > ../out; cat ../out
        for f in text; do git show HEAD:$f | tail -1; done
        /usr/bin/git rev-parse HEAD; echo "$_"
        GIT_DIR=/none; git rev-parse HEAD v1; echo "$_"
        hash -t git
        git log --oneline -3 | head -3 | cat"#;
    compare(home, code, true).await?;
    assert!(forked(home, code, false).await?);
    assert!(!forked(home, code, true).await?);
    let redirected = "git -C repo ls-files > tracked; cat tracked";
    compare(home, redirected, true).await?;
    assert!(forked(home, redirected, true).await?);
    // Git writes each commit on its own. A filter that ends before the last one ends Git too.
    for filter in [
        "head -1",
        "cat | head -n 2",
        "grep -q change",
        "grep -l change",
        "sed 1q",
    ] {
        let code = format!("git -C repo log --oneline -3 | {filter}");
        assert!(forked(home, &code, true).await?, "{code}");
    }
    let Some(rg) = ripgrep() else {
        return Ok(());
    };
    for (flag, early) in [("-n", false), ("-m1", true), ("-l", true)] {
        let log = "git -C repo log --oneline -3";
        let code = format!("PATH=$PATH:{}; {log} | rg {flag} change", rg.display());
        assert_eq!(forked(home, &code, true).await?, early, "{code}");
    }
    Ok(())
}

/// The shell opens the output before Git starts, and its variables count, not those it got.
#[tokio::test]
async fn git_sees_the_files_and_variables_of_the_shell() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    repository(home).await?;
    for code in [
        "f=.git/refs/heads/main; cp $f ../keep; git rev-parse HEAD > $f; echo $?; cp ../keep $f",
        "f=~/.gitconfig; printf '[core]\n\tabbrev = 12\n' > $f; git log -1 --format=%h > $f; cat $f; rm $f",
        "git log --oneline -1 new > new; echo $?; cat new; rm new",
        "git -C .. -C repo log --oneline -1 new > NEW; echo $?; cat NEW; rm NEW",
        "git log --oneline -1 new; git log --oneline -1 > new; cat new; rm new",
        "git show HEAD:text > text; echo $?; cat text",
        "git show HEAD~1:text >> text; cat text; git show HEAD:text > text",
        "git rev-parse HEAD >&-; echo $?",
        "git rev-parse HEAD < /dev/null",
        "GIT_DIR=/none git rev-parse HEAD; echo $?",
        "export GIT_DIR=/none; git rev-parse HEAD; echo $?",
        "HOME=$PWD/../other; git log --oneline -1",
        "export HOME=$PWD/../other; git log --oneline -1; unset HOME; git log --oneline -1",
        "unset PATH; git rev-parse HEAD 2>/dev/null; echo $?",
        "PATH=/none; git rev-parse HEAD 2>/dev/null; echo $?",
        "git() { echo own; }; git rev-parse HEAD; unset -f git; git rev-parse HEAD",
        "set -e; git rev-parse none; echo not here",
        "git rev-parse HEAD none 2>&1; echo $?",
        "git log --oneline -1 none 2>/dev/null; echo $?",
        "x=$(git show HEAD:none); echo \"$? $x\"",
        "git rev-parse HEAD | git cat-file --batch-check",
        "cd /; git rev-parse HEAD; echo $?",
        "git rev-parse HEAD & wait $!; echo $?",
    ] {
        compare(home, &format!("cd repo; {code}"), true).await?;
    }
    Ok(())
}

#[tokio::test]
async fn git_status_comes_from_the_jutils_next_to_the_shell() -> io::Result<()> {
    let Some(jutils) = std::env::var_os("JBASH_TEST_JUTILS") else {
        return Ok(());
    };
    let tmp = TempDir::new()?;
    let home = tmp.path();
    let known = repository(home).await?;
    fs::write(home.join("repo/text"), "line 1\nother\n")?;
    fs::write(home.join("repo/below/a b"), "")?;
    let wide = "git init -q wide && cd wide || exit
        for i in {10..59}; do mkdir $i; echo $i | tee $i/{1..9} >/dev/null; done; git add .
        git -c user.name=A -c user.email=a@example.com commit -qm 1; echo x >> 30/5";
    run(shell(Path::new("/bin/bash"), home).args(["-c", wide]), "").await?;
    let bin = home.join("bin");
    fs::create_dir(&bin)?;
    let program = bin.join("jbash");
    fs::copy(support::jbash(env!("CARGO_BIN_EXE_jbash")), &program)?;
    fs::copy(&jutils, bin.join("jutils"))?;
    // Whoever starts one of these gets an error.
    let without = |names: &str| {
        format!("(version 1)(allow default)(deny process-exec (regex #\"/bin/({names})$\"))")
    };
    // The shell itself looks at the files.
    let inside = [
        "git -C repo status --short; echo $?",
        "cd repo; git status --porcelain | head -1; echo \"$? ${PIPESTATUS[*]}\"",
        "cd repo; x=$(git status -s); echo \"$x\"; git diff --stat; pwd; cat text",
        "cd repo; git diff | tail -n 3; git diff --quiet || echo changed",
        "cd repo; git diff --name-only HEAD~1 HEAD; git diff --cached --check; echo $?",
        "cd repo; git status --short text; git status --porcelain -- text",
        "cd repo/below; git diff --stat; git diff -- ../text | grep -c '^+'; cat ../text",
        "cd repo; cp text ../keep; seq 200 > text; export COLUMNS=30; git diff --stat HEAD~1
        unset COLUMNS; git diff --stat HEAD~1; cp ../keep text",
        // In so many folders other threads help.
        "cd wide; git status -s; git diff --stat; pwd",
        "cd repo; { git status -s; git diff; } > new; cat new; rm new",
        // Longer than a pipe takes at once.
        "cd repo; cp text ../keep; seq 20000 > text; git diff | head -n 5; cp ../keep text",
    ];
    let answered = [
        "cd repo; git status -s > ../out; git diff --stat >> ../out; cat ../out",
        "cd repo; GIT_OPTIONAL_LOCKS=0 git status --short",
        "cd repo; git diff --exit-code HEAD~1 -- text > ../out; echo $?; cat ../out",
        "cd repo; git diff | awk 'NR > 2'; git diff | sed 's/line/row/'",
        "cd repo; git grep -n line; echo $?; git --no-optional-locks grep -c other -- '*xt'",
        "x=$(git -C repo grep -l line); echo \"$x\"; cd repo; git grep -n line",
        "cd repo; git grep -n e | head -1",
        // In such a format Git starts only for an uncertain commit.
        "cd repo; git log --oneline -Snowhere; echo $?; x=$(git log --format=%s -Gnowhere); echo \"$? $x\"",
        "cd repo; git log --oneline -Snowhere | head -1; git log --format=%h -Gnowhere | cat",
    ];
    let left = [
        "cd repo; exec git diff --stat",
        "cd repo; git log --oneline -Sline; git log --format=%s -Sline | head -1",
        "cd repo; git log -Snowhere; echo $?; git log -Sline; git log --stat -Gline | cat",
        "cd repo; git grep -n line HEAD; git grep -w line; git grep '('; echo $?",
        "cd repo/below; git status --short",
        "cd repo; git status --short --branch; git diff --stat HEAD~1; git status --short x",
        "cd repo; GIT_DIR=/none git status --short; echo $?",
        "cd repo; PATH=/none /usr/bin/git status --short; echo $?",
        "cd /; git status --short; echo $?",
    ];
    // The shell has tried it already, so the JUtils next to it is not asked again.
    let mut once = vec![
        "cd repo; git status --short nothere below; echo $?; git diff -- ':(top)text' | cat".into(),
        "cd repo; git log --format=%s -S'line 2' | head -n 1; echo \"${PIPESTATUS[*]}\"".into(),
    ];
    // That one writes everything at once, and only the code of Git shows that its reader left.
    let readers = [
        "head -n 1",
        "head -c 5",
        "cat | head -n 1",
        "cut -c1-9 | head -n 1",
        "tail -n +2 | head -n 1",
        "grep -m1 1",
        "grep -q 1",
        "grep -l 1",
        "sed 2q",
        "awk 'NR == 1 { exit }'",
    ];
    for reader in readers {
        for git in ["git diff", "git grep -n 1"] {
            once.push(format!(
                "cd repo; {git} | {reader}; echo \"${{PIPESTATUS[*]}}\"
                set -eo pipefail; {git} | {reader} > ../out; echo went on"
            ));
        }
    }
    for group in [
        "{ git diff; }",
        "(git diff)",
        "{ git diff | cat; }",
        "f() { git diff; }; f",
        "{ git grep -n 1; echo more; }",
    ] {
        once.push(format!(
            "cd repo; {group} | head -n 1; echo \"${{PIPESTATUS[*]}}\""
        ));
    }
    // More than the pipes and the filters between Git and its last reader can hold.
    let lines: String = (1..200_000).map(|n| format!("{n}\n")).collect();
    fs::write(home.join("repo/text"), lines)?;
    // The shell takes this JUtils, but it does not run.
    let broken = home.join("broken");
    fs::create_dir(&broken)?;
    fs::hard_link(&program, broken.join("jbash"))?;
    fs::write(broken.join("jutils"), &fs::read(&jutils)?[..4096])?;
    fs::set_permissions(broken.join("jutils"), fs::Permissions::from_mode(0o755))?;
    for code in &once {
        let mut cmd = shell(&broken.join("jbash"), home);
        let actual = run(cmd.args(["-c", code]), "").await?;
        let mut cmd = shell(Path::new("/bin/bash"), home);
        assert_eq!(actual, run(cmd.args(["-c", code]), "").await?, "{code}");
        if known {
            let mut cmd = shell(Path::new("/usr/bin/sandbox-exec"), home);
            cmd.args(["-p", &without("git")]).arg(broken.join("jbash"));
            let actual = (actual, code);
            assert_ne!(
                actual,
                (run(cmd.args(["-c", code]), "").await?, code),
                "Git itself runs"
            );
        }
    }
    fs::write(home.join("repo/text"), "line 1\nother\n")?;
    let all = [(&inside[..], "git|jutils"), (&answered, "git"), (&left, "")];
    for (code, names) in all
        .iter()
        .flat_map(|(codes, names)| codes.iter().map(move |code| (code, names)))
    {
        let mut cmd = shell(&program, home);
        let actual = run(cmd.args(["-c", code]), "").await?;
        let mut cmd = shell(Path::new("/bin/bash"), home);
        assert_eq!(actual, run(cmd.args(["-c", code]), "").await?, "{code}");
        if known && !names.is_empty() {
            let mut cmd = shell(Path::new("/usr/bin/sandbox-exec"), home);
            cmd.args(["-p", &without(names)]).arg(&program);
            assert_eq!(actual, run(cmd.args(["-c", code]), "").await?, "{code}");
        }
    }
    Ok(())
}

/// The JUtils next to the shell knows how many lines `head` takes, and nobody else does.
#[tokio::test]
async fn a_search_of_git_ends_when_head_has_its_lines() -> io::Result<()> {
    let Some(jutils) = std::env::var_os("JBASH_TEST_JUTILS") else {
        return Ok(());
    };
    let tmp = TempDir::new()?;
    let home = tmp.path();
    if !repository(home).await? {
        return Ok(());
    }
    for i in 0..9 {
        fs::write(home.join(format!("repo/a{i}")), format!("foo {i}:x\nfoo\n"))?;
    }
    fs::write(home.join("repo/shut"), "foo\n")?;
    // More than a pipe holds, so the code of Git does not depend on who is faster.
    fs::write(home.join("repo/long"), "1\n".repeat(200_000))?;
    let mut cmd = shell(Path::new("/usr/bin/git"), home);
    let out = run(cmd.args(["-C", "repo", "add", "."]), "").await?;
    assert!(out.status.success(), "{out:?}");
    let bin = home.join("bin");
    fs::create_dir(&bin)?;
    let program = bin.join("jbash");
    fs::copy(support::jbash(env!("CARGO_BIN_EXE_jbash")), &program)?;
    fs::copy(&jutils, bin.join("jutils"))?;
    let right = |mode| {
        let mode = fs::Permissions::from_mode(mode);
        fs::set_permissions(home.join("repo/shut"), mode)
    };
    let bash = async |code: &str| {
        let mut cmd = shell(Path::new("/bin/bash"), home);
        run(cmd.args(["-c", &format!("cd repo; {code}")]), "").await
    };
    // Neither Git nor the last file can be opened.
    for code in [
        "git grep -n foo | head -3",
        "git grep -n foo | cut -c1-9 | head -n 3",
        "git grep foo | head -5 | sort -r",
        "git grep -h foo -- 'a*' shut | cut -d: -f1 | cut -c2- | head",
        "for i in 1 2; do git --no-pager grep -c foo | head -$i; done",
    ] {
        let expected = bash(code).await?;
        right(0)?;
        let rules = "(version 1)(allow default)(deny process-exec (regex #\"/bin/git$\"))";
        let mut cmd = shell(Path::new("/usr/bin/sandbox-exec"), home);
        cmd.args(["-p", rules]).arg(&program);
        let actual = run(cmd.args(["-c", &format!("cd repo; {code}")]), "").await?;
        right(0o644)?;
        assert_eq!(actual, expected, "{code}");
    }
    // `head` can need more lines than it takes, or the search is another one.
    for code in [
        "git grep -h foo | cut -s -d: -f2 | head -4",
        "git grep foo | grep -v 'foo$' | head -4",
        "git grep foo | sort -r | head -3",
        "git grep foo | tail -n +5 | head -3",
        "git grep foo | cut -c1-9 | tail -3",
        "{ git grep foo; } | head -3",
        "f() { git grep foo; }; f | head -3",
        "git grep foo $(git grep -l foo | tail -2) | head -3",
        "git grep \"$(git grep -h foo | tail -4 | head -1)\" | head -3",
        "git grep -l foo | head -2 >/dev/null; git grep -l foo",
        "x=$(git grep -l foo | head -n 2); echo \"$x\"",
        "git grep 1 long | head -3; echo \"${PIPESTATUS[*]}\"",
    ] {
        let mut cmd = shell(&program, home);
        let actual = run(cmd.args(["-c", &format!("cd repo; {code}")]), "").await?;
        assert_eq!(actual, bash(code).await?, "{code}");
    }
    // Another program that is called `git`, which JUtils starts.
    let other = home.join("other/git");
    fs::write(
        &other,
        "#!/bin/bash\necho \"$0 $*\"\n/usr/bin/env\n/bin/ps -o args= -p $$\n",
    )?;
    fs::set_permissions(&other, fs::Permissions::from_mode(0o755))?;
    let code = "PATH=$HOME/other:$PATH; git grep foo | head -4711";
    let mut cmd = shell(&program, home);
    let out = String::from_utf8(run(cmd.args(["-c", code]), "").await?.stdout).unwrap();
    assert!(
        out.contains("other/git grep foo\n") && out.contains("PATH="),
        "{out}"
    );
    assert!(!out.contains("4711"), "{out}");
    Ok(())
}

/// A ripgrep that only says that it was started. The shell sees its release in the path.
fn stand_in(home: &Path, release: &str) -> io::Result<()> {
    let bin = home.join("Cellar/ripgrep").join(release).join("bin");
    fs::create_dir_all(&bin)?;
    fs::create_dir_all(home.join("bin"))?;
    fs::write(bin.join("rg"), "#!/bin/sh\necho started\n")?;
    fs::set_permissions(bin.join("rg"), fs::Permissions::from_mode(0o755))?;
    let link = home.join("bin/rg");
    if link.symlink_metadata().is_ok() {
        fs::remove_file(&link)?;
    }
    symlink(bin.join("rg"), link)
}

/// The folder with Homebrew's ripgrep, if it is one that the shell knows.
fn ripgrep() -> Option<&'static Path> {
    let known = |bin: &&Path| {
        bin.join("rg").canonicalize().is_ok_and(|program| {
            let program = program.to_string_lossy();
            ["15.2.", "16.0."]
                .iter()
                .any(|release| program.contains(&format!("/Cellar/ripgrep/{release}")))
        })
    };
    ["/opt/homebrew/bin", "/usr/local/bin"]
        .map(Path::new)
        .into_iter()
        .find(known)
}

/// What the code prints when `rg` comes from the folder `bin`.
async fn search(mut shell: Command, bin: &Path, code: &str) -> io::Result<String> {
    shell.env("PATH", format!("{}:/usr/bin:/bin", bin.display()));
    let out = run(shell.args(["-c", code]), "").await?;
    assert!(out.stderr.is_empty(), "{code} {out:?}");
    Ok(String::from_utf8(out.stdout).unwrap())
}

fn searched(home: &Path) -> io::Result<()> {
    fs::create_dir_all(home.join("src/b"))?;
    for (name, text) in [
        ("src/a.rs", "fn one\nlet x\nfn two\n"),
        ("src/b/c.txt", "one\nfn c\n"),
        ("src/.ignore", "skip\n"),
        ("src/skip", "fn skip\n"),
    ] {
        fs::write(home.join(name), text)?;
    }
    Ok(())
}

#[tokio::test]
async fn searches_run_without_the_program_of_ripgrep() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    searched(home)?;
    let all = "src/a.rs:fn one\nsrc/a.rs:fn two\nsrc/b/c.txt:fn c\n";
    let cases = [
        ("rg fn src", all),
        ("rg fn src > out; cat out; rm out", all),
        ("rg fn src >> src/new; cat src/new; rm src/new", all),
        // The search finds what the file has already, unless it writes there itself.
        (
            "echo 'fn old' > src/new; rg fn src | sort >> src/new; cat src/new; rm src/new",
            "fn old\nsrc/a.rs:fn one\nsrc/a.rs:fn two\nsrc/b/c.txt:fn c\nsrc/new:fn old\n",
        ),
        (
            "echo 'fn old' > src/new; rg -l fn src | sort >> src/new 2>&1; cat src/new; rm src/new",
            "fn old\nsrc/a.rs\nsrc/b/c.txt\nsrc/new\n",
        ),
        (
            "echo 'fn old' > src/new; rg fn src >> src/new; cat src/new; rm src/new",
            "fn old\nsrc/a.rs:fn one\nsrc/a.rs:fn two\nsrc/b/c.txt:fn c\n",
        ),
        (
            "echo 'fn old' > src/new; rg fn src | sort > src/new; cat src/new; rm src/new",
            all,
        ),
        ("rg fn src > out 2>&1; cat out; rm out", all),
        (
            "{ rg let src; rg fn src/b; } > src/new; cat src/new; rm src/new",
            "src/a.rs:let x\nsrc/b/c.txt:fn c\n",
        ),
        (
            "{ echo fn; rg fn src -g '!a.rs'; } > src/new; cat src/new; rm src/new",
            "fn\nsrc/b/c.txt:fn c\n",
        ),
        (
            "f=src/b/c.txt; rg fn src > $f; cat $f; printf 'one\\nfn c\\n' > $f",
            &all[..32],
        ),
        (
            "f=src/new; touch $f; rg --files src > $f; cat $f; rm $f",
            "src/a.rs\nsrc/b/c.txt\nsrc/new\n",
        ),
        (
            "{ rg let src; } 2>/dev/null; echo \"$_\"",
            "src/a.rs:let x\nsrc\n",
        ),
        (
            "rg -n fn src/a.rs; rg fn < src/a.rs",
            "1:fn one\n3:fn two\nfn one\nfn two\n",
        ),
        ("rg -c fn src/a.rs src/skip", "src/a.rs:2\nsrc/skip:1\n"),
        (
            "rg -l fn src | sort | head -1; echo \"${PIPESTATUS[*]}\"",
            "src/a.rs\n0 0 0\n",
        ),
        ("x=$(rg -c fn src/a.rs); echo \"$? $x\"", "0 2\n"),
        (
            "if rg let src; then echo yes; fi; ! rg let src; echo $?",
            "src/a.rs:let x\nyes\nsrc/a.rs:let x\n1\n",
        ),
        (
            "rg absent src; echo $?; rg absent src | wc -l",
            "1\n       0\n",
        ),
        ("rg absent src | cat; echo \"${PIPESTATUS[*]}\"", "1 0\n"),
        (
            "touch out; rg fn src/none src/b 2>/dev/null > out; echo $?; cat out; rm out",
            "2\nsrc/b/c.txt:fn c\n",
        ),
        // ripgrep tells about a missing path and searches the others.
        (
            "rg fn src/none 2>&1; echo $?",
            "rg: src/none: IO error for operation on src/none: \
             No such file or directory (os error 2)\n2\n",
        ),
        (
            "rg let none src 2>&1 | sort; echo \"${PIPESTATUS[*]}\"",
            "rg: none: No such file or directory (os error 2)\nsrc/a.rs:let x\n2 0\n",
        ),
        (
            "{ rg let none src | wc -l; } 2>&1",
            "rg: none: No such file or directory (os error 2)\n       1\n",
        ),
        (
            // A path that is missing could be the new file for the output, so that is there already.
            "echo > out; { rg let none src > out; } 2>&1; rg let none src > out 2>&1; cat out; rm out",
            "rg: none: No such file or directory (os error 2)\n\
             rg: none: No such file or directory (os error 2)\nsrc/a.rs:let x\n",
        ),
        (
            "rg let none src 2>/dev/null; echo $?; rg --no-messages let none src | cat",
            "src/a.rs:let x\n2\nsrc/a.rs:let x\n",
        ),
        (
            "ln -s src to; rg let to; rm to; (set -e; rg let none src 2>/dev/null; echo not here)",
            "to/a.rs:let x\nsrc/a.rs:let x\n",
        ),
        ("set -o pipefail; rg absent src | cat; echo $?", "1\n"),
        ("(set -e; rg absent src; echo not here); echo $?", "1\n"),
        (
            "cd src; rg -n fn a.rs; rg --files | sort",
            "1:fn one\n3:fn two\na.rs\nb/c.txt\n",
        ),
        (
            "cd src/b; rg fn .. | sort",
            "../a.rs:fn one\n../a.rs:fn two\n../b/c.txt:fn c\n",
        ),
        ("cat src/a.rs | rg fn | rg -v two", "fn one\n"),
        (
            "mkdir many; for i in {1..300}; do echo \"fn $i\" > many/$i.py; done; rg -c fn many/*.py \
             | wc -l; rg -I 'fn 29.' many/*.py none 2>/dev/null | sort | head -2; rm -r many",
            "     300\nfn 290\nfn 291\n",
        ),
        (
            "for f in src/a.rs src/b/c.txt; do rg -c fn $f; done",
            "2\n1\n",
        ),
        ("rg fn src -g '*.rs' | cut -d: -f1 | uniq", "src/a.rs\n"),
        (
            "(cd src; rg one a.rs); f() { rg \"$@\"; }; f -N one src/a.rs",
            "fn one\nfn one\n",
        ),
        (
            "rg() { echo own; }; rg fn src; unset -f rg; rg let src",
            "own\nsrc/a.rs:let x\n",
        ),
    ];
    let bin = home.join("bin");
    for release in ["15.2.1_1", "16.0.0", "15.2.0"] {
        stand_in(home, release)?;
        assert_eq!(
            search(jbash(home), &bin, "rg fn src").await?,
            all,
            "{release}"
        );
    }
    for (code, answer) in cases {
        assert_eq!(search(jbash(home), &bin, code).await?, answer, "{code}");
    }
    let whole = format!("{}/bin/rg fn src", home.display());
    assert_eq!(search(jbash(home), Path::new("/none"), &whole).await?, all);
    // ripgrep says the same. Its threads give the files in any order.
    let sorted = |text: &str| {
        let mut lines: Vec<_> = text.lines().map(str::to_owned).collect();
        lines.sort();
        lines
    };
    if let Some(bin) = ripgrep() {
        for (code, answer) in cases {
            // Here the real one can read the file before `sort` empties it.
            if code.contains("| sort > src/new") {
                continue;
            }
            let real = search(shell(Path::new("/bin/bash"), home), bin, code).await?;
            assert_eq!(sorted(&real), sorted(answer), "{code}");
        }
    }
    Ok(())
}

/// What could change the answer, or is not known here, is for ripgrep.
#[tokio::test]
async fn ripgrep_starts_when_its_answer_could_be_another() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    searched(home)?;
    fs::write(home.join(".env"), "fn secret\n")?;
    fs::create_dir(home.join("keys"))?;
    fs::write(home.join("keys/a"), "fn secret\n")?;
    std::os::unix::fs::symlink("keys", home.join("harmless"))?;
    std::os::unix::fs::symlink(".env", home.join("plain"))?;
    let bin = home.join("bin");
    stand_in(home, "15.2.0")?;
    for code in [
        "rg --json fn src",
        "rg -j1 fn src/none src",
        "rg fn .env",
        // Only what is behind these links has a private name.
        "rg fn harmless",
        "rg fn harmless/a",
        "rg fn src harmless/a none",
        "rg fn plain",
        "export RIPGREP_CONFIG_PATH=$HOME/config; rg fn src",
        "RIPGREP_CONFIG_PATH=config rg fn src",
        "HOME=$PWD/other; rg fn src",
        "export XDG_CONFIG_HOME=$PWD/other; rg fn src",
        "trap '' PIPE; rg fn src",
        "rg --files src > new; cat new; rm new",
        // The shell makes this file before ripgrep looks for its paths.
        "rg fn src/a.rs new > new; cat new; rm new",
        "rg -l fn src src/new >> src/new 2>&1; cat src/new; rm src/new",
        "rg fn new &> new; cat new; rm new",
        "rg fn src new 2>/dev/null > new; cat new; rm new",
        "rg fn src new 2>/dev/null | sort > new; cat new; rm new",
        "rg fn src new 2>&1 | sort > new; cat new; rm new",
        "rg --no-messages fn src new > new; cat new; rm new",
        "echo '*' > src/.ignore; rg fn src > src/.ignore; cat src/.ignore; rm src/.ignore",
        "echo '*' > .gitignore; ln -s .gitignore new; rg fn src > new; cat new; rm new .gitignore",
        "rg fn src > src/b/c.txt > out; cat out; rm out",
        "rg fn src | awk 1",
        "rg fn src | cat | head -1; : $PIPESTATUS",
        // Here it depends on the time whether ripgrep has written everything.
        "yes fn | head -n 22000 > long; rg fn long | head -n 1",
    ] {
        assert_eq!(
            search(jbash(home), &bin, code).await?,
            "started\n",
            "{code}"
        );
    }
    for release in ["15.1.0", "15.20.0", "17.0.0"] {
        stand_in(home, release)?;
        assert_eq!(search(jbash(home), &bin, "rg fn src").await?, "started\n");
    }
    // One that is not from Homebrew can be any release.
    fs::copy(home.join("Cellar/ripgrep/15.2.0/bin/rg"), home.join("rg"))?;
    assert_eq!(search(jbash(home), home, "rg fn src").await?, "started\n");
    Ok(())
}

/// A search that has enough leaves before the end of its input, which ends the command before it.
/// With `rg -m1` and `rg -l` the shell said 0 for that one.
#[tokio::test]
async fn a_search_that_has_enough_ends_the_command_before_it() -> io::Result<()> {
    let Some(rg) = ripgrep() else {
        return Ok(());
    };
    let tmp = TempDir::new()?;
    let home = tmp.path();
    fs::write(home.join("long"), "a\n".repeat(1 << 19))?;
    for filter in [
        "grep -q a",
        "grep -l a",
        "grep -m1 a",
        "rg -m1 a",
        "rg -n --max-count 2 a",
        "rg -l a",
        "rg a | rg -m1 a",
    ] {
        let code = format!(
            "PATH={}:$PATH; set -o pipefail; cat long | {filter}; echo \"$? ${{PIPESTATUS[*]}}\"",
            rg.display()
        );
        compare(home, &code, true).await?;
    }
    Ok(())
}

/// `head` ends the commands before it, but only those that still write. These are the codes on a
/// Mac that has little else to do, a busy one can also give 0.
#[tokio::test]
async fn searches_end_with_the_codes_that_head_leaves() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    stand_in(home, "15.2.0")?;
    fs::create_dir(home.join("t"))?;
    // Each count has a letter, which is in so many rows. With its file a row has 64 bytes.
    let counts = [
        256, 257, 384, 385, 512, 513, 768, 769, 1024, 1025, 1280, 1281, 1792, 1793, 2340, 2341,
        4864, 4865,
    ];
    let mut files = vec![String::new(); 300];
    for row in 0..4865 {
        let letters: String = ('A'..)
            .zip(counts)
            .filter(|&(_, count)| row < count)
            .map(|(letter, _)| letter)
            .collect();
        files[row % 300] += &format!("{row:04} {letters:.<51}\n");
    }
    for (name, text) in (1000..).zip(files) {
        fs::write(home.join(format!("t/{name}")), text)?;
    }
    for (count, filters, printed, codes) in [
        // Most filters write 16 KiB at a time.
        (256, "cut -c1-99 | head -5", 5, "0 0 0"),
        (257, "cut -c1-99 | head -5", 5, "0 141 0"),
        (512, "cut -c1-99 | head -257", 257, "0 0 0"),
        (513, "cut -c1-99 | head -257", 257, "0 141 0"),
        (257, "sed -n 1,999p | head -5", 5, "0 141 0"),
        (257, "tail -n +1 | head -5", 5, "0 141 0"),
        (257, "grep -v none | head -5", 5, "0 141 0"),
        // ripgrep writes 8 KiB at a time, ends without a signal and ignores its last block.
        (256, "rg . | head -5", 5, "0 0 0"),
        (257, "rg . | head -5", 5, "0 1 0"),
        (384, "rg . | head -129", 129, "0 0 0"),
        (385, "rg . | head -129", 129, "0 1 0"),
        // These read everything first and write it at once.
        (1280, "sort | head -5", 5, "0 0 0"),
        (1281, "sort | head -5", 5, "0 141 0"),
        (1281, "cut -c1-99 | sort | head -5", 5, "0 0 141 0"),
        (1024, "tail -n 5000 | head -5", 5, "0 0 0"),
        (1025, "tail -n 5000 | head -5", 5, "0 141 0"),
        // So the next one can write more before its reader is gone.
        (384, "sort | cut -c1-99 | head -5", 5, "0 0 0 0"),
        (385, "sort | cut -c1-99 | head -5", 5, "0 0 141 0"),
        (1792, "sort | cut -c1-99 | head -5", 5, "0 0 141 0"),
        (1793, "sort | cut -c1-99 | head -5", 5, "0 141 141 0"),
        (1280, "sort | rg . | head -5", 5, "0 0 0 0"),
        (1281, "sort | rg . | head -5", 5, "0 0 1 0"),
        // One before the last filter has another block on its way.
        (768, "grep -v none | cut -c1-99 | head -5", 5, "0 0 141 0"),
        (769, "grep -v none | cut -c1-99 | head -5", 5, "0 141 141 0"),
        (512, "cut -c1-99 | rg . | head -5", 5, "0 0 1 0"),
        (513, "cut -c1-99 | rg . | head -5", 5, "0 141 1 0"),
        (768, "rg . | cut -c1-99 | head -5", 5, "0 0 141 0"),
        (769, "rg . | cut -c1-99 | head -5", 5, "0 1 141 0"),
        (2340, "grep -v none | cut -d: -f1 | head -5", 5, "0 0 0 0"),
        (2341, "grep -v none | cut -d: -f1 | head -5", 5, "0 0 141 0"),
        (4864, "grep -v none | cut -d: -f1 | head -5", 5, "0 0 141 0"),
        (
            4865,
            "grep -v none | cut -d: -f1 | head -5",
            5,
            "0 141 141 0",
        ),
        // ripgrep itself has several threads for folders and ends with 0.
        (4865, "head -5", 5, "0 0"),
        (4865, "head -300 | cut -c1-99 | head -5", 5, "0 0 0 0"),
        (4865, "cut -c1-99 | tail -5", 5, "0 0 0"),
        // The search has to go on for the one row in the last file.
        (4865, "grep :4799 | head -5", 1, "0 0 0"),
        (4865, "cut -c1-99 | rg :4799 | head -5", 1, "0 0 0 0"),
    ] {
        let letter = (b'A' + counts.iter().position(|&c| c == count).unwrap() as u8) as char;
        let code =
            format!("rg {letter} t | {filters} > out; echo \"${{PIPESTATUS[*]}}\"; wc -l < out");
        let own = search(jbash(home), &home.join("bin"), &code).await?;
        assert_eq!(own, format!("{codes}\n{printed:8}\n"), "{count} {filters}");
    }
    Ok(())
}

/// The search went on until the filters had written so much that their codes were certain, also
/// for scripts that never ask for them. What asks is listed in `unread.rs`.
#[tokio::test]
async fn searches_end_with_the_last_line_for_head_if_nobody_asks_for_codes() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    stand_in(home, "15.2.0")?;
    let last = home.join("t/last");
    fs::create_dir_all(&last)?;
    // Enough for each thread of the search, which takes files before folders. When it comes to a
    // folder that it cannot read, the stand-in for the program has to answer.
    for name in 0..600 {
        fs::write(home.join(format!("t/{name}")), "one\ntwo\n")?;
    }
    fs::set_permissions(&last, fs::Permissions::from_mode(0o0))?;
    // Startup file, script and whether the search ends early.
    let mut rows: Vec<(&str, String, bool)> = Vec::new();
    for (filters, early) in [
        ("head -5", true),
        ("cat | head -5", true),
        ("cut -c1-99 | head -5", true),
        ("grep -v two | cut -c1-99 | head -n 5", true),
        ("rg -v two | cat | cut -d: -f1 | head -5", true),
        // Only the whole search shows these.
        ("grep -v one | grep -v two | head -5", false),
        ("sort | head -5", false),
        ("cut -c1-99 | head -2000", false),
        // Another filter could count its lines, and here only the size tells.
        ("sed -n 1,9p | head -5", false),
        ("uniq -c | head -5", false),
    ] {
        rows.push(("", format!("rg . t | {filters}"), early));
    }
    let search = "rg . t | cut -c1-99 | head -5";
    for code in [
        format!("cd . && LC_ALL=C {search}; echo ---; pwd"),
        format!("x=1; export y=$x; for f in a \"$x\" *.rs; do {search}; done"),
        format!("if {search}; then echo $?; elif true; then ({search}); else {{ :; }} fi 2>&1"),
        format!("{search}; cat <<< $x; cat << E\n$x\nE"),
        // Without filters the code of ripgrep is certain at once.
        "rg . t | head -5; echo ${PIPESTATUS[0]}".into(),
    ] {
        rows.push(("", code, true));
    }
    for part in [
        "echo ${PIPESTATUS[0]}",
        "echo \"$PIPESTATUS\"",
        "echo $PIPE\\\nSTATUS",
        "echo $PIPE{STATUS,X}",
        "echo $P{IPESTATUS,Q}",
        "echo $PIPESTATU{S,T}",
        "for y in $PIPE{STATUS,X}; do echo $y; done",
        "cat $PIPE{STATUS,X}",
        "/bin/echo $PIPE{STATUS,X}",
        "echo ${!x}",
        "echo ${x[1]}",
        "echo ${x@P}",
        "echo ${x:$y}",
        "echo ${x:y}",
        "echo $((x))",
        "echo $(true)",
        "echo `true`",
        "cat <(true)",
        "cat << E\n$((x))\nE",
        "eval x",
        "source x",
        ". x",
        "set -o pipefail",
        "export",
        "export -p",
        "export x",
        "printf -v 'x[y]' z",
        "test -v 'x[y]'",
        "$x y",
        "\"eval\" x",
        "ev''al x",
        "\\eval x",
        "((x))",
        "[[ x -eq y ]]",
        "f() { true; }",
        "while false; do true; done",
        "case x in *) true ;; esac",
        "x=(1 2)",
        "x[y]=1",
        "RANDOM=$x",
        "OPTIND=$x",
        "BASHPID=$x",
        "for RANDOM in $x; do true; done",
        "trap 'echo $PIPESTATUS' EXIT",
        "shopt -s expand_aliases",
    ] {
        rows.push(("", format!("if true; then {search}; {part}\nfi"), false));
    }
    for (startup, part) in [
        ("f() { echo $PIPESTATUS; }", "f"),
        ("shopt -s expand_aliases; alias e='echo $PIPESTATUS'", "e"),
        ("trap 'echo $PIPESTATUS' EXIT", "true"),
        ("trap 'echo $PIPESTATUS' DEBUG", "true"),
        ("trap 'echo $PIPESTATUS' ERR", "false"),
        ("declare -n x=PIPESTATUS", "echo $x"),
        ("declare -i x", "x=PIPESTATUS"),
        ("set -o pipefail", "echo $?"),
        ("", "true"),
    ] {
        rows.push((startup, format!("{search}; {part}"), false));
    }
    let path = format!("{}:/usr/bin:/bin", home.join("bin").display());
    let wrong = stream::iter(rows.iter().enumerate()).map(async |(at, (startup, code, early))| {
        let file = home.join(format!("startup{at}"));
        fs::write(&file, startup)?;
        let mut shell = jbash(home);
        shell.env("PATH", &path).env("BASH_ENV", file);
        // Only the last script is traced.
        if at + 1 == rows.len() {
            shell.env("PS4", "${PIPESTATUS[0]} ").arg("-x");
        }
        let out = run(shell.args(["-c", code]), "").await?;
        let started = String::from_utf8(out.stdout).unwrap().contains("started");
        io::Result::Ok((started == *early).then_some((startup, code)))
    });
    let wrong: Vec<_> = wrong.buffer_unordered(8).try_collect().await?;
    let wrong: Vec<_> = wrong.into_iter().flatten().collect();
    fs::set_permissions(&last, fs::Permissions::from_mode(0o755))?;
    assert!(wrong.is_empty(), "{wrong:#?}");
    Ok(())
}

/// A range such as `[a-z]` follows LC_COLLATE, also where letters are bytes.
#[tokio::test]
async fn ranges_follow_the_order_of_the_locale() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    fs::write(home.join("f"), b"abc\nABC\nZz\n_a\nMixed 9\n\xe9x\n9\n")?;
    let checks = [
        "LANG=en_US.UTF-8 LC_CTYPE=C",
        "LC_COLLATE=en_US.UTF-8",
        "LANG=en_US.UTF-8 LC_COLLATE=C",
        "LANG=en_US.UTF-8",
    ]
    .into_iter()
    .flat_map(|locale| {
        [
            "grep '[a-z]' f",
            "grep -c '[A-Z]' f",
            "cat f | grep '[A-Z]' | head -5",
            "sed -n '/[A-Z]/p' f",
            "tr a-z A-Z < f",
            "grep -r '[a-z]' f",
            "grep -rn '[A-Z]' .",
            "cat f | tr -d A-C",
            "LC_ALL=C grep '[a-z]' f | wc -l",
        ]
        .map(|code| format!("unset LC_ALL; export {locale}; {code}"))
    });
    for code in checks {
        compare(home, &code, true).await?;
    }
    Ok(())
}

/// Waits until eight pieces of ripgrep are in the pipe, or until the shell has ended.
fn until_full(reader: &io::PipeReader, shell: &mut std::process::Child) -> io::Result<()> {
    let (mut before, mut same) = (0, 0);
    // The system can give a pipe less room, so nothing new for a second is enough.
    while before < 8 * 8190 && same < 1000 && shell.try_wait()?.is_none() {
        let mut now: nix::libc::c_int = 0;
        // SAFETY: FIONREAD writes one number.
        assert_eq!(
            unsafe { nix::libc::ioctl(reader.as_raw_fd(), nix::libc::FIONREAD, &mut now) },
            0
        );
        same = if now == before { same + 1 } else { 0 };
        before = now;
        std::thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}

/// ripgrep ends without a signal when its reader is gone. How depends on what is left to write.
#[test]
fn searches_end_like_ripgrep_without_a_reader() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    stand_in(home, "15.2.0")?;
    fs::create_dir(home.join("t"))?;
    fs::write(home.join("t/short"), "needle\n".repeat(1170))?;
    fs::write(home.join("t/long"), "needle\n".repeat(1171))?;
    // Eight pieces fit into the pipe.
    fs::create_dir(home.join("u"))?;
    fs::write(home.join("u/nine"), "needle\n".repeat(9 * 1170))?;
    fs::write(home.join("u/ten"), "needle\n".repeat(9 * 1170 + 1))?;
    // This reader leaves when the pipe is full. ripgrep does not look at the end of its last piece.
    let late = [
        ("rg needle u/nine", 0),
        ("rg needle u/ten", 1),
        ("cat u/nine | rg needle", 0),
        ("cat u/ten | rg needle", 1),
    ];
    let gone = [
        ("rg needle t/short", 0),
        ("rg needle t/long", 1),
        ("rg needle t", 0),
        ("rg needle t/long t/short", 0),
        ("rg --sort path needle t/long t/short", 1),
        ("cat t/short | rg needle", 0),
        ("cat t/long | rg needle", 1),
        ("rg needle t | rg needle", 1),
        ("rg needle t | cut -c1-9", 141),
        ("rg absent t", 1),
    ];
    let late = late.map(|(code, answer)| (code, answer, true));
    let gone = gone.map(|(code, answer)| (code, answer, false));
    for (code, answer, late) in late.into_iter().chain(gone) {
        let end = |mut shell: Command, bin: &Path| {
            let (reader, writer) = io::pipe()?;
            let reader = late.then_some(reader);
            let path = format!("{}:/usr/bin:/bin", bin.display());
            let code = format!("{code}; echo $? > code");
            let shell = shell.env("PATH", path).as_std_mut();
            let mut shell = shell.args(["-c", &code]).stdout(writer).spawn()?;
            if let Some(reader) = reader {
                until_full(&reader, &mut shell)?;
            }
            let out = shell.wait_with_output()?;
            assert!(out.stderr.is_empty(), "{code} {out:?}");
            fs::read_to_string(home.join("code"))
        };
        assert_eq!(
            end(jbash(home), &home.join("bin"))?,
            format!("{answer}\n"),
            "{code}"
        );
        if let Some(bin) = ripgrep() {
            let real = end(shell(Path::new("/bin/bash"), home), bin)?;
            assert_eq!(real, format!("{answer}\n"), "{code}");
        }
    }
    Ok(())
}
