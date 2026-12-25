# JBash

JBash is an experimental, native ARM64 shell for M4 Macs. It runs commands, script files, piped input and interactive sessions. Its Rust interpreter embeds a patched [Brush](https://github.com/reubeno/brush) core, the Brush parser and builtins, and the VT editor. GNU Bash is used only in the test and benchmark harnesses.

This development build is for evaluating trusted scripts. Read the [compatibility matrix](docs/compatibility.md) before using it for real work.

On one M4, JBash extracted a 64 KiB payload from a data URI in 4.38 ms versus 1,635 ms in macOS Bash. With a 1 KiB payload macOS Bash was faster. At 30 concurrent sessions JBash completed 555 synthetic agent command sequences per second versus 473 for macOS Bash. See the [benchmarks, controls and limitations](docs/performance.md) for where the speedups apply.

## Build and try

Use a native ARM64 terminal with Xcode Command Line Tools and a Rust toolchain. This checkout was built with Rust and Cargo 1.100.0 on macOS 26.6.2. Run Cargo **from the repository root** so it picks up the M4 setting in `.cargo/config.toml`. Dependencies are locked. The executable targets M4 instructions and has no compatibility guarantee on older CPUs.

```sh
cargo build --release --locked
file target/release/jbash
target/release/jbash --version
target/release/jbash -c 'a=(apple silicon); printf "%s\n" "${a[*]}"'
printf '%s\n' 'echo "$1"' | target/release/jbash -s -- hello
target/release/jbash --noprofile --norc -i
```

Use `exit` to leave the interactive session. To run a trusted file, use `target/release/jbash path/to/script.sh arg1 arg2`. Use `-n` for parsing only. An existing script's shebang still selects its original interpreter when invoked directly.

The shell inherits its environment. Noninteractive startup can run `BASH_ENV`. Interactive shells may read `~/.bashrc` and login shells may read `/etc/profile` and a user profile. History defaults to `~/.jbash_history`. A startup file can override that setting. Use a private, empty home for isolated trials.

```sh
mkdir -p target/demo
env -i HOME="$PWD/target/demo" PATH=/usr/bin:/bin TERM=xterm-256color \
  "$PWD/target/release/jbash" --noprofile --norc -i
```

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
