# Reproduce the JBash shell comparison

[Raw results](shell-results.json) include exact scripts, executable hashes, versions and all samples. In each task, each object in `rounds_us` records competitors in launch order. The pair for each shell is wall time and total child CPU time in microseconds. The median uses wall time.

## Run

1. Use macOS with Python 3, Xcode Command Line Tools and a release build of JBash at `~/.local/bin/jbash`. The recorded pair used JBash `5764784` and JUtils `af6c3cd`.
2. Put `brush`, `fish` and `nu` on PATH. Set `BASH5` to the absolute path of Homebrew Bash if it differs from `/opt/homebrew/bin/bash`. The [versions](shell-results.json#L8) identify the builds. Bash, Fish and Nushell came from privately unpacked Homebrew bottles. Upstream [brush-shell 0.5.0](https://crates.io/crates/brush-shell/0.5.0) used its published lockfile and default features. In the extracted crate, run `cargo build --release --locked --bin brush` and add its `target/release` to PATH. That release uses the same brush-core 0.6.0 baseline as the [patched core](../vendor/brush-core/Cargo.toml).
3. From the JBash checkout, run the following. Set `--revision` to your release commit. The script writes `shell-results.json` in the new directory.

```sh
script="$PWD/bench/compare_shells.py"
work=$(mktemp -d) && cd "$work" && python3 -I "$script" --revision 5764784
```

## What was timed

[The runner](compare_shells.py) creates a fresh temporary home with 16 synthetic 64 KiB logs, each containing 1,024 lines and exactly one match. It starts one shell per script. Each script counts lines with `cat | wc -l`, counts matching lines with `grep -F | wc -l`, or uses `grep -cF` directly, once per file. The other tasks hash a 1 MiB file with `shasum -a 256` and print a single line with a builtin. No persistent shell or opt-in optimization is used.

Shell startup and child processes are included. Each shell sees only a disposable HOME and TMPDIR and the system utility PATH. Startup configuration is disabled where applicable. Zsh uses `-f`, Homebrew Bash uses `--noprofile --norc`, Fish uses `--no-config`, and Nu uses `--no-config-file --no-history`. Nu uses `^` for external utilities and `print` for the one-line output. The runner captures stdout and stderr. Terminal and interactive workloads can behave differently.

The runner checks independent expected bytes, empty stderr and exit zero on every invocation. Each task gets one discarded warmup per shell followed by 31 rounds in shuffled order using seed 42. Divide the competitor median by JBash’s before rounding. Call a tie when the difference is below 5% of JBash time or the lower median won fewer than 22 of 31 paired rounds. All reported leads and losses cleared both cutoffs.

[Earlier M4 measurements](../docs/benchmarks.md) cover other workloads, including sustained sessions and concurrent runs.
