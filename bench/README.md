# Reproduce the JBash shell comparison

[Raw results](shell-results.json) include exact scripts, executable hashes, versions and all samples. In each task, each object in `rounds_us` records competitors in launch order. The pair for each shell is wall time and total child CPU time in microseconds. The median uses wall time.

## Run

1. Use macOS with Python 3, Xcode Command Line Tools and a release build of JBash, given with `--jbash` (default `~/.local/bin/jbash`). The recorded pair used JBash `02b5b3c` and JUtils `2cc38da`. The machine was busy with other work, `load_average` in the results gives the values at the start of the run (1 minute: 58).
2. Put `brush`, `fish` and `nu` on PATH. Set `BASH5` to the absolute path of Homebrew Bash if it differs from `/opt/homebrew/bin/bash`. The [versions](shell-results.json#L13) identify the builds. Bash, Fish and Nushell came from privately unpacked Homebrew bottles. Upstream [brush-shell 0.5.0](https://crates.io/crates/brush-shell/0.5.0) used its published lockfile and default features. In the extracted crate, run `cargo build --release --locked --bin brush` and add its `target/release` to PATH. That release uses the same brush-core 0.6.0 baseline as the [patched core](../vendor/brush-core/Cargo.toml).
3. From the JBash checkout, run the following. Set `--revision` to your release commit. The script writes `shell-results.json` in the new directory.

```sh
script="$PWD/bench/compare_shells.py"
work=$(mktemp -d) && cd "$work" && python3 -I "$script" --revision 02b5b3c \
  --jbash "$HOME/.local/bin/jbash"
```

## Loops, function calls and lines

[Language results](language-results.json) record 31 rounds with seed 42. Each sample contains elapsed and child CPU time in microseconds. The file contains 5,000 copies of `example line with spaces`, each followed by a newline. Each script must print the expected integer and a newline, exit successfully and leave stderr empty. The runner discards one warmup per shell and script.

Use the setup above. The non-system executables shared a private directory on PATH, including a byte-identical copy of installed JBash. The extra directory contains `dash`, `ksh` and `zsh`. Supply the actual Dash version because it lacks a version flag. Omit `--extra-shells` to compare the nine default shells. Run outside the checkout to keep recorded results intact.

```sh
script="$PWD/bench/compare_shells.py"
bin=/absolute/path/to/shells
work=$(mktemp -d) && cd "$work" &&
  PATH="$bin:$PATH" BASH5="$bin/bash" python3 -I "$script" --language \
  --revision 22fe479 --jbash "$bin/jbash" --extra-shells "$bin" 0.5.13.6
```

The [older archive](shell-language.json) has eight workloads in milliseconds, including the source scripts used for this comparison. The new runner also covers Fish and the Nushell line loop. Nushell iterates over `open --raw lines | lines`. The POSIX-style shells use `while read -r`. This compares completed scripts, including the input method of each shell.

## First five search hits

The baseline used the installed JBash `a3271f7` built with JUtils `931d639`. Build the new shell with the reader from JUtils `d8d9c93`. The test points both shells at the same JUtils executable from `84981a3`, so changes to standalone CLI speed cannot account for the difference.

```sh
python3 -I bench/head.py "$BEFORE" "$AFTER" --rg-head "$JUTILS" --rounds 21 --seed 291953
python3 -I bench/head.py "$BEFORE" "$AFTER" --rg-head "$JUTILS" --rg-cut --rounds 13 --seed 291956
```

Each shuffled group starts 1, 10 or 30 clients. Each client runs one or four previews on 4 KiB or 8 MiB of cached 64-byte lines. Every line matches `entry|warning`. The runner verifies exact stdout, empty stderr and status zero before reporting wall time for the group and per-process resources. The second command also selects the first 20 bytes per line.

On an Apple M3 Ultra with macOS 27.0.1 in the C locale, JBash beat the previous build in 251 of 252 pairs without the column filter. With that filter, four searches at 30 clients went from 46.667 to 12.963 ms on 4 KiB and 50.925 to 18.037 ms on 8 MiB. The fastest external command in these groups was macOS `grep -En -m 5` under Dash. `rg_max` uses ripgrep 16 with the same limit. Both can stop at the fifth match. `native` runs JBash with `--no-fuse`.

## JUtils path in a variable

Build JBash at `5a1e215` and at the revision under test with the same sibling JUtils `931d639`. Put both native executables in one directory and pass their paths in that order.

```sh
python3 -I bench/head.py /path/to/before /path/to/after --variable "$HOME/.local/bin/jutils" --rounds 21 --seed 291769
```

Each fresh shell sets `u="$HOME/jutils"` in a temporary home with a link to the supplied executable. It runs `LC_ALL=C "$u" head -n 5 FILE` once or four times on a cached 4 KiB or 8 MiB file. Each line has 64 bytes. The runner checks all output bytes, empty stderr and successful exit. For an alternative using only macOS tools, `dash_head` runs `/usr/bin/head` under Dash without setting a variable. The `native` row is the candidate with `--no-fuse`.

For each size, client count and repetition count, take the median of `wall_ms` per shell across the shuffled rounds. Group time runs from the first launch to the last exit. CPU is the mean per client including waited children. Peak RSS is the median per client and does not sum simultaneous processes. To check the ordinary command name, replace `--variable` with `--jutils`.

## What was timed

[The runner](compare_shells.py) creates a fresh temporary home with 16 synthetic 64 KiB logs, each containing 1,024 lines and exactly one match. It starts one shell per script. Each script counts lines with `cat | wc -l`, counts matching lines with `grep -F | wc -l`, or uses `grep -cF` directly, once per file. The other tasks hash a 1 MiB file with `shasum -a 256` and print a single line with a builtin. No persistent shell or opt-in optimization is used.

Shell startup and child processes are included. Each shell sees only a disposable HOME and TMPDIR, `SHELL=/bin/zsh` and the system utility PATH. The extra entry `JBash without SHELL` runs JBash with SHELL unset and is not part of the README tables. Startup configuration is disabled where applicable. Zsh uses `-f`, Homebrew Bash uses `--noprofile --norc`, Fish uses `--no-config`, and Nu uses `--no-config-file --no-history`. Nu uses `^` for external utilities and `print` for the one-line output. The runner captures stdout and stderr. Terminal and interactive workloads can behave differently.

The runner checks independent expected bytes, empty stderr and exit zero on every invocation. Each task gets one discarded warmup per shell followed by 31 rounds in shuffled order using seed 42. Divide the competitor median by JBash’s before rounding. Call a tie when the difference is below 5% of JBash time or the lower median won fewer than 22 of 31 paired rounds. The README tables name every loss and tie.

[Earlier M4 measurements](../docs/benchmarks.md) cover other workloads, including sustained sessions and concurrent runs.
