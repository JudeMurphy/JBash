# JBash

**A native ARM64 command shell for Apple M4 Macs, built in Rust with hand-tuned AArch64 assembly.**

JBash runs familiar Bash syntax at an interactive prompt, in scripts, and across dozens of parallel shell sessions. It’s designed for developers and coding agents like Claude Code and Codex. JBash parses and executes commands itself, with GNU Bash serving as the reference for compatibility tests and benchmarks.

[Quick start](#quick-start) · [M4 benchmarks](#m4-benchmarks) · [Compatibility](docs/compatibility.md) · [Installation](#optional-user-installation)

## M4 benchmarks

**From 1.64 seconds to 4.38 milliseconds.** This one line reads a data URI from a file and prints everything after the last comma. With a 64 KiB Base64 payload, JBash ran it **374× faster than macOS Bash** and **382× faster than GNU Bash 5.3**.

```bash
uri=$(<"$1"); printf '%s\n' "${uri##*,}"
```

JBash reads the file directly and searches backward for the comma once. Earlier versions of JBash tested progressively shorter prefixes against a regular expression. The same optimization handles everyday expressions like `"${path##*/}"`, which extracts a filename from a path.

| Workload | JBash | macOS Bash 3.2 | GNU Bash 5.3 |
| --- | ---: | ---: | ---: |
| Extract a 64 KiB payload | **4.38 ms** | 1,635.30 ms | 1,673.49 ms |
| Rewrite 320 paths in a test report | **3.17 ms** | 952.82 ms | 5.22 ms |
| Read and print a 1.38 MB file | **3.99 ms** | 28.87 ms | 26.86 ms |
| Extract a 1 KiB payload | 2.89 ms | **2.76 ms** | 4.83 ms |
| Start a shell and run `printf ready` | 2.43 ms | **1.65 ms** | 3.98 ms |

**30 concurrent sessions, 555 command sequences per second.** In a synthetic coding-agent workload, each shell searched source code, printed selected lines, sorted file paths and counted lines. JBash completed 17% more sequences per second than macOS Bash (473) and 40% more than GNU Bash (397).

These are medians from 21 rounds on one 10-core M4. Timings include shell startup. Large speedups depend on the operation and input size. The [full results](docs/performance.md) cover 88,935 standard launches at 1, 8, 16 and 30 sessions, plus the file benchmarks, p95 latency, CPU time and peak memory.

## What runs today

| Use | Tested features |
| --- | --- |
| Interactive terminal | Line editing, history, Tab completion, aliases, Ctrl-C, Ctrl-Z and `fg` |
| Bash scripts | Functions, indexed and associative arrays, loops, arithmetic, `[[ … ]]`, globbing and parameter expansion |
| Automation | Pipelines, `pipefail`, redirection, heredocs, command and process substitution, traps and PID waits |

**Experimental.** Both the M4 build and the Rust-only scanner build matched GNU Bash 5.3.20 in **1,125 comparisons** covering output, errors, exit status and filesystem changes. Job control, startup files, some builtins and expansion edge cases still differ. Use trusted scripts and check the [compatibility matrix](docs/compatibility.md) before relying on JBash.

## Quick start

Use an M4 Mac with Xcode Command Line Tools and Rust. The tested build used Rust 1.100.0 on macOS 26.6.2. Run Cargo from the repository root so it picks up [`target-cpu=apple-m4`](.cargo/config.toml). Older CPUs may lack required instructions.

```sh
git clone https://github.com/JudeMurphy/JBash.git
cd JBash
cargo build --release --locked
file target/release/jbash
target/release/jbash --version
```

Try the same basename operation across an array, then run a command from standard input.

```sh
target/release/jbash -c 'files=(src/main.rs src/lib.rs); printf "%s\n" "${files[@]##*/}"'
# main.rs
# lib.rs

printf '%s\n' 'echo "$1"' | target/release/jbash -s -- hello
# hello
```

Run a trusted script with `target/release/jbash path/to/script.sh arg1 arg2`. Use `-n` to check syntax without executing the script. Invoking a script directly still uses the interpreter named in its shebang.

### Try an interactive session

Start with an isolated home directory and a minimal environment. Type `exit` to leave. Your default shell stays unchanged.

```sh
mkdir -p -m 700 target/demo
env -i HOME="$PWD/target/demo" PATH=/usr/bin:/bin TERM=xterm-256color \
  "$PWD/target/release/jbash" --noprofile --norc -i
```

JBash normally inherits its environment. Noninteractive startup can run `BASH_ENV`. Interactive shells may read `~/.bashrc` and login shells may read `/etc/profile` and a user profile. History defaults to `~/.jbash_history`. A startup file can override that setting.

## Inside JBash

The interpreter embeds a patched [Brush core](vendor/brush-core), the [Brush](https://github.com/reubeno/brush) parser and builtins, and a VT terminal editor.

- **32 bytes at a time.** A hand-written [AArch64 NEON scanner](vendor/brush-core/src/literal.rs) identifies plain ASCII words that can skip field splitting and pathname expansion. Short inputs use Rust. Build with `--features rust-scan` to compare the Rust implementation.
- **Fewer process launches.** Builtins run inside the shell. Eligible external commands use macOS `posix_spawnp`. Commands that need descriptor remapping or foreground terminal control follow the general execution path.
- **Behavior checked against Bash.** The [test harness](tests/compat.py) gives both shells identical synthetic inputs in separate directories. [Native tests](tests/native.rs) exercise 10,000 parser inputs and compare the two scanners byte by byte. [Terminal tests](tests/system.py) exercise job control, cancellation and descriptor cleanup.

## Optional user installation

From the repository root, create a link if that name is free. Rebuilding this checkout updates what the link runs.

```sh
mkdir -p "$HOME/.local/bin"
ln -s "$PWD/target/release/jbash" "$HOME/.local/bin/jbash"
"$HOME/.local/bin/jbash" --version
```

To uninstall, remove only a link pointing at this checkout. Keep history and scripts unless you choose to delete them.

```sh
link="$HOME/.local/bin/jbash"
if [ "$(readlink "$link")" = "$PWD/target/release/jbash" ]; then unlink "$link"; fi
```

No changes to `/etc/shells`, `chsh`, system executables or shell startup files are needed. The project is a development build with a local ad hoc signature. It has no notarized installer.

## Verify

Build the release binary first. Set `GNU_BASH` to a trusted, current GNU Bash 5.3 executable. The Python harnesses default to `target/oracle/bash53` when `--bash` is omitted. The tests use temporary directories inside `target`, controlled environments and synthetic inputs. Run them without elevated privileges.

```sh
cargo fmt --check
cargo clippy --locked --release --all-targets -- -D warnings
cargo test --locked --release
/usr/bin/python3 tests/compat.py --bash "$GNU_BASH" --fuzz 1024
/usr/bin/python3 tests/system.py
```

See [performance](docs/performance.md) for the benchmark procedure and [handoff](docs/handoff.md) for source provenance, the tested milestone and priorities.
