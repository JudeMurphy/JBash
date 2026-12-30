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

## Explicit JUtils pipelines

Use JBash `1d36747` for `BEFORE`, the new release for `AFTER` and one matching new `jutils` binary for both. JBash builds include the sibling JUtils reader. The old shell included JUtils `d8d9c93`. To include extra competitors, put `gtail`, `gcut`, `uu-tail`, `uu-cut` and `mawk` on PATH.

```sh
python3 -I bench/head.py "$BEFORE" "$AFTER" --pipe-cut "$JUTILS" --rounds 7 --seed 293081
python3 -I bench/head.py "$BEFORE" "$AFTER" --pipe-cut "$JUTILS" --rounds 31 --paired-only --seed 293082
```

Each fresh JBash runs `LC_ALL=C jutils tail -5 FILE | LC_ALL=C jutils cut -c1-20` once or four times. The control uses the new shell with `--no-fuse`. macOS Bash, Dash, ksh and zsh run `tail` and `cut`. Dash also runs the additional programs. The mawk command stores five prefixes in a ring. All inputs have four newline-terminated records in the C locale. Each run checks stdout, empty stderr and exit status.

Median times on an Apple M3 Ultra running macOS 27.0.1, with other work on the machine. Time is measured from the first start until the last client finishes. CPU is mean time per client in each group. RSS is median peak resident memory across clients. Each result is the median of 31 rounds.

| File | Clients | Pipelines each | Previous ms | New ms | CPU ms, previous → new | RSS MiB, previous → new | Wins of 31 |
|---|---:|---:|---:|---:|---:|---:|---:|
| 4 KiB | 1 | 1 | 3.525 | 3.410 | 2.634 → 2.496 | 5.00 → 4.98 | 17 |
| 4 KiB | 1 | 4 | 3.785 | 3.855 | 3.048 → 2.967 | 5.13 → 5.09 | 14 |
| 4 KiB | 10 | 1 | 9.114 | 8.810 | 2.889 → 2.886 | 5.00 → 5.00 | 21 |
| 4 KiB | 10 | 4 | 11.098 | 11.589 | 4.040 → 4.161 | 5.13 → 5.09 | 16 |
| 4 KiB | 30 | 1 | 24.644 | 24.691 | 2.836 → 2.855 | 5.00 → 5.00 | 14 |
| 4 KiB | 30 | 4 | 27.510 | 26.229 | 4.451 → 4.320 | 5.13 → 5.09 | 19 |
| 8 MiB | 1 | 1 | 5.479 | 4.002 | 4.486 → 3.118 | 15.20 → 5.19 | 31 |
| 8 MiB | 1 | 4 | 11.978 | 6.145 | 10.757 → 5.120 | 39.50 → 5.30 | 31 |
| 8 MiB | 10 | 1 | 14.575 | 13.516 | 5.751 → 3.725 | 15.21 → 5.20 | 23 |
| 8 MiB | 10 | 4 | 34.317 | 17.340 | 16.653 → 7.423 | 43.52 → 5.54 | 31 |
| 8 MiB | 30 | 1 | 35.958 | 29.046 | 5.364 → 3.548 | 15.20 → 5.19 | 27 |
| 8 MiB | 30 | 4 | 68.668 | 40.569 | 19.610 → 7.513 | 43.53 → 5.50 | 30 |

For the 8 MiB file, the update reduced elapsed time in 173 of 186 pairs. CPU time and median peak RSS per client fell in all 186. The 4 KiB control showed no consistent change, with 101 wins in 186 pairs. The shell can now recognize the pair when the script explicitly names JUtils. It keeps just the requested bytes while preserving both pipeline statuses. For the executable check, JBash reads a 4 KiB header and still checks both slices of a universal build.

The separate seven-round comparison includes GNU coreutils 9.13, uutils 0.13.0 and mawk 1.3.4-20261228. Times below are group medians in milliseconds. Shells with native tools use macOS commands.

| File | Clients | Pipelines each | JBash | Fastest rival | Rival time | macOS Bash | macOS Dash |
|---|---:|---:|---:|---|---:|---:|---:|
| 4 KiB | 1 | 1 | 3.703 | Dash + mawk | 6.001 | 12.53 | 7.35 |
| 4 KiB | 1 | 4 | 3.801 | Dash + mawk | 16.832 | 24.86 | 19.84 |
| 4 KiB | 10 | 1 | 7.484 | Dash + mawk | 8.673 | 15.85 | 12.94 |
| 4 KiB | 10 | 4 | 8.986 | Dash + mawk | 24.253 | 37.29 | 30.18 |
| 4 KiB | 30 | 1 | 19.902 | Dash + mawk | 23.374 | 35.21 | 25.13 |
| 4 KiB | 30 | 4 | 26.076 | Dash + mawk | 54.390 | 79.18 | 69.22 |
| 8 MiB | 1 | 1 | 3.848 | Dash + mawk | 5.964 | 134.91 | 133.60 |
| 8 MiB | 1 | 4 | 6.363 | Dash + mawk | 23.165 | 554.76 | 538.78 |
| 8 MiB | 10 | 1 | 11.790 | Dash + mawk | 14.161 | 227.37 | 231.92 |
| 8 MiB | 10 | 4 | 17.725 | Dash + mawk | 46.867 | 858.67 | 877.96 |
| 8 MiB | 30 | 1 | 36.547 | Dash + mawk | 34.567 | 457.58 | 485.06 |
| 8 MiB | 30 | 4 | 34.128 | Dash + mawk | 76.527 | 1562.25 | 1565.64 |

JBash had the fastest median in 11 of 12 rows. With a single 8 MiB read and 30 clients, Dash running mawk finished in 34.57 ms and JBash in 36.55 ms. JBash used 3.80 ms of CPU per client against 5.62 ms in that row. The control for 30 clients running four 8 MiB pipelines each took 989.60 ms with `--no-fuse` and 34.13 ms with fusion. All programs produced the same output. Compare programs within a run because the load on this shared Mac varied.

In a follow-up we kept only the two JBash builds and Dash running mawk on 8 MiB at 30 clients. To repeat it, keep `before`, `after` and `mawk` in `names` and restrict the timed loops to this file size and client count. Use 41 rounds and seed 293095. With one pipeline, JBash took 24.96 ms and Dash with mawk took 30.62 ms. JBash finished first between them in 32 of 41 pairs. With four pipelines the times were 37.00 and 71.37 ms, with 41 wins. The single-pipeline ranking changed between runs.

## Four searches per shell

Use a warm 8 MiB log with a matching code at the start of every 4,096th row. Each fresh shell runs four `jutils batch rg -n '^[EW][0-9]+:' log :: tail -5` commands. The script checks output bytes, stderr and exit status before recording time. Put native JBash `355d558` and JUtils `f1c206d` in `$OLD`.

Group medians in milliseconds on an M3 Ultra with macOS 27.0.1, 17 shuffled rounds. The three Bash controls ran the same commands with the new JUtils. The local GNU build used `-O3 -g0`. The command below reproduces the two JBash workloads and includes a small file control.

| Shells | Previous pair | New pair | macOS Bash 3.2 | GNU 5.3.20 | Local GNU 5.3.20 |
|---:|---:|---:|---:|---:|---:|
| 1 | 61.03 | 10.92 | 26.55 | 29.59 | 27.54 |
| 10 | 64.38 | 13.45 | 31.43 | 34.72 | 32.54 |
| 30 | 96.89 | 26.71 | 59.56 | 61.99 | 59.29 |

At 30 shells, CPU per shell fell from 68.13 ms to 14.05 ms. Median peak resident memory rose from 5.30 to 5.47 MiB. The gain depends on the file size and pattern. A separate paired run showed no consistent gain on 4 KiB files.

```sh
python3 -I bench/head.py "$OLD/jbash" target/release/jbash --before-jutils "$OLD/jutils" --rg-tail ../JUtils/target/release/jutils --hits codes --large-mib 8 --paired-only --seed 297702 --rounds 17
```

For the compatibility check, build the `compat` example in release mode. Run the command again without `--fuse` for the external control. The runner compares status, both output streams and the filesystem in separate temporary directories. Use `--jobs 1 --timings 5 --with-shell` for per-case timings in shuffled order with a login-style SHELL variable.

```sh
target/release/examples/compat --bash "$GNU_BASH" --fuse --fuzz 1024
```

## Last five search hits

Build with a sibling JUtils checkout and keep the native JBash `748ffd8` and JUtils `6e3ce3a` executables together in `$OLD`. The comparison used an Apple M3 Ultra with macOS 27.0.1, a warm cache and `LC_ALL=C`. Put ripgrep 16, mawk 1.3.4 (20261228), `gtail` from GNU coreutils 9.13 and `uu-tail` from uutils 0.13.0 on PATH to include them.

```sh
python3 -I bench/head.py "$OLD/jbash" target/release/jbash --before-jutils "$OLD/jutils" --rg-tail ../JUtils/target/release/jutils --large-mib 4 --rg-cut --cut-first --seed 296068 --rounds 13
python3 -I bench/head.py "$OLD/jbash" target/release/jbash --before-jutils "$OLD/jutils" --rg-tail ../JUtils/target/release/jutils --large-mib 4 --rg-cut --cut-first --paired-only --seed 296041 --rounds 25
```

Each fresh shell runs one or four searches on a file of 64-byte lines containing `entry`. Each result has the last five numbered hits of `entry|warning`, limited to 20 bytes per line including the number and colon. The JBash pairs use `jutils batch` with cut before tail. Native pipelines place tail first and cut only five hits. `--no-fuse` runs the new executable as a child. The ripgrep pipelines try macOS, GNU and uutils tail. The awk commands keep a five-row buffer and format only the last five hits. Every shell must exit successfully with exact stdout and no stderr.

Group medians in milliseconds across 13 shuffled rounds. The other shell column shows the lowest median among the external commands tested for that row.

| File | Shells | Searches each | Before | After | New with --no-fuse | Fastest other shell | Other ms |
|---|---:|---:|---:|---:|---:|---|---:|
| 4 KiB | 1 | 1 | 5.314 | 2.835 | 5.067 | Dash + awk | 3.435 |
| 4 KiB | 1 | 4 | 13.020 | 3.134 | 12.372 | Dash + awk | 12.439 |
| 4 KiB | 10 | 1 | 7.889 | 5.412 | 7.830 | Dash + awk | 5.573 |
| 4 KiB | 10 | 4 | 16.454 | 6.141 | 15.005 | Dash + awk | 15.760 |
| 4 KiB | 30 | 1 | 18.940 | 12.382 | 17.347 | Dash + awk | 11.707 |
| 4 KiB | 30 | 4 | 49.977 | 15.905 | 39.073 | Dash + awk | 35.816 |
| 4 MiB | 1 | 1 | 10.473 | 3.392 | 5.719 | Dash + mawk | 11.132 |
| 4 MiB | 1 | 4 | 32.946 | 4.762 | 14.751 | Dash + mawk | 43.464 |
| 4 MiB | 10 | 1 | 13.727 | 5.642 | 8.181 | Dash + mawk | 13.185 |
| 4 MiB | 10 | 4 | 39.722 | 7.748 | 17.351 | Dash + mawk | 46.800 |
| 4 MiB | 30 | 1 | 24.772 | 11.753 | 16.457 | Dash + mawk | 23.913 |
| 4 MiB | 30 | 4 | 60.503 | 15.368 | 36.124 | Dash + mawk | 70.717 |

The new pair beat the earlier pair in 155 of 156 trials. Dash with awk had the lower median for 30 shells running one 4 KiB search each. With 30 shells and four 4 MiB searches each, median CPU time per shell fell from 39.69 to 5.74 ms. Median peak RSS per shell fell from 19.53 to 5.41 MiB. These figures come from `wait4` for each shell, so RSS does not sum a pipeline’s processes.

The second command ran only the two JBash pairs with another seed. The new pair won 300 of 300 trials. The group of 30 shells running four searches each on the 4 MiB file went from 78.42 to 18.40 ms in this repeat. Concurrent load varied between runs.

## Clip numbered matches before head

Use JBash `ddc35b4` built beside JUtils `081c3e6` for the baseline. Put the matching native executables in `$OLD`. Build each checkout under test with `cargo build --release --locked` with JUtils first. Both shells run the same command with their respective JUtils.

```sh
python3 -I bench/head.py "$OLD/jbash" "target/release/jbash" --before-jutils "$OLD/jutils" --rg-head "../JUtils/target/release/jutils" --rg-cut --cut-first --seed 293185 --rounds 11 --large-mib 4
python3 -I bench/head.py "$OLD/jbash" "target/release/jbash" --before-jutils "$OLD/jutils" --rg-head "../JUtils/target/release/jutils" --rg-cut --cut-first --seed 293186 --rounds 23 --large-mib 4 --paired-only
```

Each fresh shell runs `jutils batch rg -n 'entry|warning' log :: cut -c1-20 :: head -5` once or four times in the C locale. Every 64-byte row matches. The runner checks exact output, shell status and empty stderr for every client. On 8 MiB the baseline printed the requested bytes but returned a failure. Use 4 MiB for a timed comparison with correct results from both builds.

Group medians in milliseconds on an Apple M3 Ultra, macOS 27.0.1, warm files, concurrent work. Each of 11 rounds shuffles all contenders. Wins count pairs faster than the previous build. The `--no-fuse` column uses the new executables. Dash with macOS awk was the fastest external command by median in every row. The other runs use Bash, ksh, zsh and Dash with grep, Dash with ripgrep 16, both searches with a five-hit limit, and Dash with mawk where installed.

| File | Shells | Searches each | Previous | New | `--no-fuse` | Dash + awk | Wins of 11 |
|---|---:|---:|---:|---:|---:|---:|---:|
| 4 KiB | 1 | 1 | 4.726 | 2.475 | 4.365 | 2.851 | 10 |
| 4 KiB | 1 | 4 | 11.450 | 3.068 | 10.850 | 11.628 | 11 |
| 4 KiB | 10 | 1 | 7.298 | 4.807 | 6.957 | 4.951 | 10 |
| 4 KiB | 10 | 4 | 15.499 | 5.471 | 14.999 | 14.530 | 11 |
| 4 KiB | 30 | 1 | 17.240 | 10.890 | 16.303 | 11.166 | 11 |
| 4 KiB | 30 | 4 | 50.672 | 13.914 | 37.427 | 28.506 | 11 |
| 4 MiB | 1 | 1 | 8.870 | 2.586 | 4.375 | 2.482 | 11 |
| 4 MiB | 1 | 4 | 29.983 | 3.744 | 11.258 | 10.380 | 11 |
| 4 MiB | 10 | 1 | 12.067 | 4.560 | 6.775 | 4.527 | 11 |
| 4 MiB | 10 | 4 | 36.674 | 6.420 | 15.416 | 13.998 | 11 |
| 4 MiB | 30 | 1 | 25.165 | 11.055 | 15.364 | 10.675 | 11 |
| 4 MiB | 30 | 4 | 61.274 | 15.146 | 36.741 | 29.362 | 11 |

On 4 MiB, awk can exit after five lines. It finished a single search sooner at each client count. JBash scans to the end to check for binary data. With four searches per shell and 30 clients, the median of per-client CPU averages fell from 41.11 to 6.03 ms and median peak RSS fell from 19.63 to 5.44 MiB. A separate 23-round run with only the two JBash builds measured 60.26 to 14.67 ms on this workload. The new build won all 276 pairs across both sizes, both search counts and all three client counts in that repeat.

## Unnumbered searches

Use `LC_ALL=C jutils batch rg 'entry|warning' log :: head -5` for the first five matching lines without line numbers. With a matching JUtils, JBash can handle this single batch inside the shell in the C locale when stderr is a blocking pipe and SIGPIPE can be delivered. A miss returns 1 and emits the same diagnostic as the CLI. The reader stops matching after five hits and checks the rest of the file for binary data. The `-m` controls can stop reading after the fifth match.

Each agent started one fresh shell on an M3 Ultra. These are warm-file median wall times in milliseconds until all clients finished, with a blocking stderr pipe. The first number uses JBash `4fa1133` and JUtils `5dbd3e6`. The second uses matching new arm64 builds. Each row used 17 randomized pairs per client count. A clipped search takes the first 20 bytes of each match before selecting five lines.

| Searches per shell | 1 client | 10 clients | 30 clients |
|---|---:|---:|---:|
| One, 8 MiB | 5.16 → 2.97 | 8.91 → 4.97 | 18.26 → 10.97 |
| Four, 8 MiB | 14.23 → 4.36 | 22.87 → 7.37 | 51.51 → 18.64 |
| Four clipped, 8 MiB | 43.89 → 4.62 | 52.12 → 7.43 | 90.64 → 19.15 |

For one client with a 4 KiB file, one search went from 4.52 to 2.39 ms and four from 10.26 to 2.53 ms. Each new single-client case won all 17 pairs. Four clipped 8 MiB searches used 41.50 → 3.97 ms of CPU. These timings exclude model latency and terminal rendering.

An independent 17-round comparison used the universal macOS binaries and added external programs. A single clipped 8 MiB search took 3.69 ms with the new pair and 3.57 ms with macOS awk, the fastest external command tested. Repeating it four times took 47.35 ms with the older pair, 5.60 ms with the new pair and 12.57 ms with awk. External programs can stop reading after the fifth match.

Put the earlier releases in `$OLD`, the new arm64 pair in `$NEW` and universal binaries in `$UNIVERSAL`. Run from the JBash root with ripgrep 16.0.0 and mawk 1.3.4 (20261228) on PATH. The fourth command checks the regular-file stderr fallback.

```sh
python3 -I bench/head.py "$OLD/jbash" "$NEW/jbash" --before-jutils "$OLD/jutils" --rg-head "$NEW/jutils" --unnumbered --agent-pipe --paired-only --rounds 17 --seed 301248
python3 -I bench/head.py "$OLD/jbash" "$NEW/jbash" --before-jutils "$OLD/jutils" --rg-head "$NEW/jutils" --unnumbered --agent-pipe --paired-only --rounds 17 --rg-cut --cut-first --seed 301249
python3 -I bench/head.py "$OLD/jbash" "$UNIVERSAL/jbash" --before-jutils "$OLD/jutils" --rg-head "$UNIVERSAL/jutils" --unnumbered --agent-pipe --rg-cut --cut-first --clients 1 --rounds 17 --seed 301337
python3 -I bench/head.py "$OLD/jbash" "$NEW/jbash" --before-jutils "$OLD/jutils" --rg-head "$NEW/jutils" --unnumbered --clients 10 --paired-only --rounds 37 --seed 301250
```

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
