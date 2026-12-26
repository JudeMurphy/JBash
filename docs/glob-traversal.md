# Listing paths with shell globs

This experiment used [build 515f664](https://github.com/JudeMurphy/JBash/tree/515f664998d0db04f1fed34a8b920cfdd34d3d45). See [current measurements](benchmarks.md#listing-files).

The [Rust benchmark](../bench/cases.rs) creates a fresh directory tree before starting any timers. It checks each shell’s complete output against a separately generated list of expected paths and requires exit status zero and empty stderr. Timed output goes to `/dev/null`.

## What the scripts do

```sh
printf '%s\n' flat-4096/*.rs
printf '%s\n' flat-4096/*
printf '%s\n' flat-4096/module_[0-9]*.rs
for f in flat-4096/*.rs; do
    if [ -f "$f" ]; then printf '%s\n' "$f"; fi
done
printf '%s\n' tree-512/pkg-*/src/*.rs
```

Each flat directory contains 128 or 4,096 visible files plus one hidden Rust file. One quarter of the visible files end in `.rs` and the rest in `.txt`. Each name includes a space. The package trees contain 64 or 512 `src` directories, each with two visible Rust files, six text files and one hidden Rust file. All shells use `LC_ALL=C` and the same temporary working directory. The concurrent test lists all 4,096 visible files in each process.

## What changed

The [expander](../vendor/brush-core/src/patterns.rs) reads each directory as it goes, retains matching names and sorts those names before joining them to their common parent. Each wildcard component has one matcher shared by all parents in that expansion. Simple, case-sensitive patterns with one unquoted star compare the fixed prefix and suffix directly. The suffix must fit after the prefix, so `ab*bc` cannot match `abc`. Other patterns still use the existing regular expression engine. Directory contents are always read again on the next expansion.

## Paired measurements

On the [M4 MacBook Air](benchmarks.md#m4-benchmarks), the [seven single-session scripts](https://github.com/JudeMurphy/JBash/blob/515f664998d0db04f1fed34a8b920cfdd34d3d45/bench/results/globs.csv) and [three parallel settings](https://github.com/JudeMurphy/JBash/blob/515f664998d0db04f1fed34a8b920cfdd34d3d45/bench/results/glob-parallel.csv) compared that universal binary with [control f9af4d4](https://github.com/JudeMurphy/JBash/tree/f9af4d49d0105ff3f38fcd874a89099f79e0066e) and five other shells. Each had one warm-up followed by 13 measured rounds in a single session or nine at each higher concurrency. The [other 14 scripts](https://github.com/JudeMurphy/JBash/blob/515f664998d0db04f1fed34a8b920cfdd34d3d45/bench/results/glob-controls.csv) used one warm-up and five measured rounds with the two JBash builds. The runner shuffles shell order each round.

Times are per-process medians in milliseconds, including startup. Ratios use unrounded medians. Peak resident memory is the largest recorded for one process in MiB.

| Workload | JBash ms | Control ms | Speedup | JBash MiB | Control MiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| 128 files, `*.rs` | 3.01 | 3.11 | 1.04× | 4.16 | 5.23 |
| 4,096 files, `*.rs` | 4.76 | 5.20 | 1.09× | 4.70 | 5.69 |
| 4,096 files, all | 5.14 | 8.00 | 1.56× | 5.95 | 6.69 |
| 4,096 files, bracket pattern | 4.49 | 5.21 | 1.16× | 5.63 | 5.75 |
| 4,096 files, `*.rs` then `-f` | 9.56 | 10.24 | 1.07× | 4.78 | 5.97 |
| 64 packages | 3.95 | 4.37 | 1.10× | 4.38 | 5.72 |
| 512 packages | 9.76 | 12.06 | 1.24× | 4.92 | 6.05 |
| 4,096 files, 8 sessions | 14.18 | 17.61 | 1.24× | 6.20 | 7.19 |
| 4,096 files, 16 sessions | 26.25 | 32.56 | 1.24× | 6.22 | 7.23 |
| 4,096 files, 30 sessions | 47.26 | 57.01 | 1.21× | 6.23 | 7.23 |
| 1,024 file checks | 6.58 | 6.77 | 1.03× | 4.84 | 4.86 |
| Batch 16,384 paths | 32.38 | 32.28 | 1.00× | 9.14 | 9.14 |
| Progress for 12,288 paths | 41.94 | 41.85 | 1.00× | 9.00 | 8.89 |
| Trim 4,096 diagnostics | 2.47 | 3.00 | 1.21× | 4.80 | 4.77 |
| Print a literal | 1.57 | 1.57 | 1.00× | 2.06 | 2.05 |
| Print 8,192 paths | 2.25 | 2.18 | 0.97× | 3.14 | 3.13 |
| Format 4,096 pairs | 2.18 | 2.25 | 1.03× | 2.94 | 2.92 |
| Extract 1,024 names | 10.35 | 10.51 | 1.02× | 6.36 | 6.41 |
| Search 32,768 lines with `case` | 6.60 | 7.18 | 1.09× | 6.02 | 6.00 |
| Search 32,768 lines with `[[ ]]` | 6.99 | 6.88 | 0.98× | 6.05 | 6.03 |
| Build an 8 MiB string | 11.19 | 10.95 | 0.98× | 39.34 | 39.36 |
| Build an 8 MiB array entry | 11.65 | 11.50 | 0.99× | 40.33 | 40.25 |
| Read 16,384 records | 45.54 | 45.42 | 1.00× | 24.97 | 24.95 |
| Agent script | 6.74 | 6.81 | 1.01× | 4.31 | 4.45 |

Listing all 4,096 visible files took **5.14 ms**, **1.56×** the control’s speed. Per-process peak memory fell from 6.69 MiB to 5.95 MiB. At 30 simultaneous sessions, median latency was 47.26 ms and throughput rose from 459.36 to 588.58 sessions per second. Dash still led on this task at all four concurrency levels.

The other 14 scripts ranged from 0.97× to 1.21× the control’s speed. Printing 8,192 paths, one log search and both string assembly tests were slightly slower. Since these scripts do not exercise the new directory scan, the differences may reflect run-to-run variation.

## Reproduce

Build `f9af4d4` in a separate checkout with `./scripts/release.sh`. Set `CONTROL` to the absolute path of its `target/universal/jbash`. Provide GNU Bash 5.3.20 at `target/oracle/bash53` in the current checkout.

```sh
./scripts/release.sh
cargo build --locked --release --example bench
export JBASH=target/universal/jbash
target/release/examples/bench \
  --shells jbash compare mac-bash gnu-bash zsh dash ksh --compare "$CONTROL" \
  --sessions 1 --repeats 13 --cases glob-128 glob-4096 glob-all-4096 \
  glob-class-4096 glob-files-4096 glob-tree-64 glob-tree-512 >target/globs.csv
target/release/examples/bench \
  --shells jbash compare mac-bash gnu-bash zsh dash ksh --compare "$CONTROL" \
  --sessions 8 16 30 --repeats 9 --cases glob-all-4096 >target/glob-parallel.csv
target/release/examples/bench \
  --shells jbash compare --compare "$CONTROL" --sessions 1 --repeats 5 \
  --cases file-tests batch-16384 progress-12288 trim-4096 warm-print print-8192 \
  pairs-8192 names-large log-large test-log-large concat-8192 \
  append-assoc-8192 records-16384 agent >target/glob-controls.csv
```
