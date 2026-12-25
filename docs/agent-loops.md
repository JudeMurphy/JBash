# JBash on shell loops and external commands

The [runner](../examples/bench.rs) compared the universal JBash build with [28d480e](https://github.com/JudeMurphy/JBash/tree/28d480eede5c09a4e5e41b3b747917680d16ace0) and five other shells on December 25, 2026. The 10-core Apple M4 MacBook Air ran macOS 26.6.2 (25G83) with 24 GiB of RAM. Rust 1.100.0 built both universal binaries. The ARM64 slices ran natively. Intel execution remains unverified.

[All seven executables](../bench/results/agent-loops.csv) ran in shuffled order at each width. The competing shells were macOS Bash 3.2.57, GNU Bash 5.3.20, Zsh 5.9, system Dash and Ksh 93u+ 2012-08-01. The [README](../README.md#checking-paths-in-a-loop) compares median time per process against each Bash and the fastest competitor.

## Workloads

Each [script](../bench/cases.rs) runs once per fresh shell. No model or network is involved.

| Case | Work per process |
| --- | --- |
| `echo-ready` | Launch the shell with `echo ready`. |
| `print-double` | Print the same 128 paths as `print-128` in one call to `printf "%s\n" "$@"`. |
| `noop-loop` | Iterate over 1,024 paths, call `:` each time and print the last path. |
| `echo-loop` | Echo 1,024 quoted path arguments containing spaces. |
| `print-loop` | Call `printf '%s\n'` once for each of 1,024 paths. |
| `test-loop` | Require 1,024 nonempty path arguments with `test -n` and print the last one. |
| `cd-loop` | Enter `src`, print the directory name and return with `cd ..` 128 times. Check the starting directory contains `src/main.rs`. |
| `file-tests` | Test 1,024 entries using `[ -f "$f" ]`. Echo the 512 regular-file hits. |
| `walk-loop` | Enter `src` once. For 256 groups of four arguments, skip the empty string, reject a directory and missing file, and print the one regular file. Return and check `src/main.rs`. |
| `paths-2048` | Expand `"$root/$p.$ext"` for 2,048 module names and print each path with `echo`. |
| `external` | Run `/usr/bin/true` four times and `/bin/echo ok` once. |
| `agent` | Check a generated Rust file and run `grep`, `head`, `sed`, `find`, `sort` and `wc` from the system path. |

All ten builtin workloads use expected bytes generated in Rust. For `external` and `agent`, the runner compares all output with the first shell. Every preflight requires a zero exit status and empty stderr. Timed processes run in a temporary directory with `LC_ALL=C`, `PATH=/usr/bin:/bin` and standard streams connected to `/dev/null`. Filesystem caches stay enabled. The measurements include shell startup, argument loading and output writes. They exclude fixture creation and terminal rendering.

## Completed scripts per second

Each batch starts 1, 8, 16 or 30 shells. The runner divides the number of completed scripts by the wall time from the earliest launch to the last completion, then takes the median across batches. At 30 sessions, the ratio divides JBash throughput by the highest throughput among the five competing shells. Values below 1× favor that shell.

| Workload | 1 | 8 | 16 | 30 | Fastest rival at 30 | vs rival |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Run `:` 1,024 times | 323.38 | 1,530.98 | 1,733.90 | 1,636.70 | Ksh 3,472.02 | 0.47× |
| Echo 1,024 paths with spaces | 277.64 | 828.64 | 871.63 | 889.14 | Ksh 3,304.75 | 0.27× |
| Call `printf` 1,024 times | 272.27 | 825.79 | 862.46 | 920.05 | Ksh 2,876.70 | 0.32× |
| Test 1,024 strings with `-n` | 305.68 | 1,494.99 | 1,551.31 | 1,725.33 | Ksh 3,345.60 | 0.52× |
| Enter `src` and return 128 times | 317.97 | 856.40 | 934.28 | 956.95 | Ksh 1,809.36 | 0.53× |
| Check 1,024 paths with `-f` | 182.57 | 336.44 | 346.87 | 349.18 | Dash 763.84 | 0.46× |
| Check and print paths in `src` | 190.77 | 404.16 | 414.69 | 421.66 | Dash 1,007.18 | 0.42× |
| Expand 2,048 paths | 192.69 | 504.53 | 493.61 | 516.42 | Ksh 2,724.76 | 0.19× |
| Run five external commands | 139.46 | 686.29 | 708.88 | 709.16 | Dash 756.29 | 0.94× |
| Run the agent script | 142.15 | 596.60 | 596.94 | 606.35 | Dash 614.89 | 0.99× |
| Run `echo ready` | 616.55 | 2,663.85 | 2,591.64 | 3,129.31 | Dash 5,029.09 | 0.62× |
| Print 128 paths with double quotes | 626.70 | 2,666.26 | 2,738.85 | 2,905.32 | Dash 4,980.46 | 0.58× |

## Paired build results

Across these 48 workload and concurrency combinations, the geometric mean of the individual latency speedups was **1.16×** and the geometric mean of throughput ratios was **1.13×**. These figures weight each script at each width equally. A real agent can spend most of its time in just one command.

The largest gain among those 48 tests was the 1,024-call `printf` loop at 30 sessions. Median latency fell from 51.06 to 27.51 ms, a 46% reduction. Throughput rose from 525.79 to 920.05 scripts/s. JBash can send each short, newline-terminated record in [one write](../src/printf.rs). Ksh still led at 2,876.70 scripts/s. In one session, the new literal `echo` and double-quoted `printf` paths cut median startup plus output from 2.42 to 1.62 ms and from 2.36 to 1.60 ms, respectively.

The mixed `agent` script took about 2% longer at one and 16 sessions than the control. The `echo` loop at eight sessions was within 0.1% of the control. Median throughput fell about 4% for the five external commands at 30 sessions. JBash’s lead over both Bash versions in single-session file tests reversed under load. At 30 sessions, the mixed `walk-loop` took 69.00 ms in JBash, 33.90 ms in macOS Bash and 24.43 ms in Dash.

Across the [full 145 paired combinations](../bench/results/builtin-controls.csv), median elapsed time fell in 112 and rose in 33. With the same equal weighting, latency speedup averaged **1.08×** and throughput reached **1.07×** the control rate. Filtering 2,048 paths with `case` at 30 sessions produced the biggest latency gain, from 67.21 to 33.68 ms. Small indexed array assembly slowed from 2.70 to 2.84 ms, the largest proportional regression. Searching 32,768 lines took 8.04 ms against 7.88 ms for the control.

[Control rows](../bench/results/builtin-controls.csv) use `compare` for 28d480e. The twelve cases below use one untimed warm-up and 13 measured batches at one session or nine at each higher width. The other controls follow the sample counts in the [reproduction commands](#reproduce-the-paired-comparison). The tables use median per-process elapsed and CPU time, nearest-rank p95 elapsed time and the maximum resident memory of any measured process. CPU and memory come from `wait4`. For a 13-sample run, p95 is the largest observed time. Each 30-session case has 270 samples per executable. Small differences can reflect scheduling noise.

Latency speedup divides the control median by the JBash median. The throughput ratio divides completed JBash scripts per second by the control rate. Both favor the current build above 1×. A faster median process can still finish in a slower batch.

### 1 session

| Case | JBash ms | Control ms | Latency speedup | JBash p95 ms | CPU ms | Peak MiB | Scripts/s | Throughput vs control |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `noop-loop` | 3.09 | 3.24 | 1.05× | 3.68 | 2.16 | 4.38 | 323.38 | 1.05× |
| `echo-loop` | 3.60 | 3.96 | 1.10× | 3.77 | 2.67 | 4.41 | 277.64 | 1.10× |
| `print-loop` | 3.67 | 4.20 | 1.14× | 3.89 | 2.72 | 4.41 | 272.27 | 1.14× |
| `test-loop` | 3.27 | 3.34 | 1.02× | 3.56 | 2.32 | 4.44 | 305.68 | 1.02× |
| `cd-loop` | 3.15 | 3.18 | 1.01× | 3.53 | 2.20 | 4.27 | 317.97 | 1.01× |
| `file-tests` | 5.48 | 6.78 | 1.24× | 6.28 | 4.26 | 4.44 | 182.57 | 1.24× |
| `walk-loop` | 5.24 | 6.17 | 1.18× | 5.76 | 4.14 | 4.58 | 190.77 | 1.18× |
| `paths-2048` | 5.19 | 6.04 | 1.16× | 6.59 | 4.13 | 4.50 | 192.69 | 1.16× |
| `external` | 7.17 | 7.19 | 1.00× | 7.45 | 5.21 | 4.13 | 139.46 | 1.00× |
| `agent` | 7.03 | 6.88 | 0.98× | 7.31 | 6.56 | 4.34 | 142.15 | 0.98× |
| `echo-ready` | 1.62 | 2.42 | 1.49× | 1.82 | 1.23 | 2.08 | 616.55 | 1.49× |
| `print-double` | 1.60 | 2.36 | 1.48× | 1.63 | 1.23 | 2.25 | 626.70 | 1.48× |

### 8 sessions

| Case | JBash ms | Control ms | Latency speedup | JBash p95 ms | CPU ms | Peak MiB | Scripts/s | Throughput vs control |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `noop-loop` | 4.71 | 5.13 | 1.09× | 5.24 | 3.33 | 4.41 | 1,530.98 | 1.05× |
| `echo-loop` | 9.22 | 9.21 | 1.00× | 9.99 | 7.54 | 4.42 | 828.64 | 1.01× |
| `print-loop` | 9.14 | 15.42 | 1.69× | 9.78 | 7.50 | 4.44 | 825.79 | 1.62× |
| `test-loop` | 4.90 | 5.06 | 1.03× | 5.41 | 3.44 | 4.47 | 1,494.99 | 1.06× |
| `cd-loop` | 9.20 | 9.25 | 1.01× | 11.58 | 7.39 | 4.31 | 856.40 | 1.02× |
| `file-tests` | 23.46 | 24.84 | 1.06× | 23.92 | 21.30 | 4.47 | 336.44 | 1.06× |
| `walk-loop` | 19.44 | 20.42 | 1.05× | 19.85 | 17.45 | 4.63 | 404.16 | 1.06× |
| `paths-2048` | 14.69 | 15.00 | 1.02× | 16.00 | 12.87 | 4.58 | 504.53 | 1.01× |
| `external` | 10.70 | 10.82 | 1.01× | 11.98 | 8.35 | 4.14 | 686.29 | 0.99× |
| `agent` | 12.70 | 12.93 | 1.02× | 13.96 | 11.03 | 4.38 | 596.60 | 1.01× |
| `echo-ready` | 2.49 | 4.00 | 1.61× | 3.03 | 1.84 | 2.08 | 2,663.85 | 1.43× |
| `print-double` | 2.57 | 3.95 | 1.54× | 3.16 | 1.89 | 2.25 | 2,666.26 | 1.39× |

### 16 sessions

| Case | JBash ms | Control ms | Latency speedup | JBash p95 ms | CPU ms | Peak MiB | Scripts/s | Throughput vs control |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `noop-loop` | 8.02 | 8.66 | 1.08× | 9.07 | 3.68 | 4.41 | 1,733.90 | 1.08× |
| `echo-loop` | 15.08 | 15.38 | 1.02× | 18.35 | 8.73 | 4.44 | 871.63 | 1.00× |
| `print-loop` | 15.79 | 28.39 | 1.80× | 19.24 | 7.77 | 4.44 | 862.46 | 1.69× |
| `test-loop` | 8.73 | 9.16 | 1.05× | 10.24 | 4.16 | 4.47 | 1,551.31 | 1.09× |
| `cd-loop` | 15.51 | 16.05 | 1.03× | 17.18 | 7.64 | 4.31 | 934.28 | 1.01× |
| `file-tests` | 45.17 | 47.86 | 1.06× | 47.67 | 24.55 | 4.47 | 346.87 | 1.08× |
| `walk-loop` | 37.18 | 39.43 | 1.06× | 39.00 | 20.40 | 4.64 | 414.69 | 1.08× |
| `paths-2048` | 29.62 | 29.89 | 1.01× | 33.40 | 17.37 | 4.58 | 493.61 | 1.01× |
| `external` | 20.71 | 21.08 | 1.02× | 28.56 | 9.59 | 4.14 | 708.88 | 1.03× |
| `agent` | 24.92 | 24.37 | 0.98× | 26.73 | 11.76 | 4.38 | 596.94 | 0.98× |
| `echo-ready` | 4.39 | 7.22 | 1.64× | 6.23 | 1.92 | 2.09 | 2,591.64 | 1.34× |
| `print-double` | 4.57 | 7.05 | 1.54× | 5.99 | 2.03 | 2.27 | 2,738.85 | 1.33× |

### 30 sessions

| Case | JBash ms | Control ms | Latency speedup | JBash p95 ms | CPU ms | Peak MiB | Scripts/s | Throughput vs control |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `noop-loop` | 14.72 | 15.52 | 1.05× | 17.61 | 4.07 | 4.41 | 1,636.70 | 1.01× |
| `echo-loop` | 25.99 | 27.63 | 1.06× | 33.56 | 9.24 | 4.44 | 889.14 | 1.02× |
| `print-loop` | 27.51 | 51.06 | 1.86× | 33.44 | 8.81 | 4.44 | 920.05 | 1.75× |
| `test-loop` | 14.68 | 15.60 | 1.06× | 17.79 | 4.24 | 4.47 | 1,725.33 | 1.08× |
| `cd-loop` | 29.56 | 29.96 | 1.01× | 31.69 | 8.11 | 4.31 | 956.95 | 1.05× |
| `file-tests` | 83.66 | 89.10 | 1.07× | 86.07 | 24.48 | 4.47 | 349.18 | 1.07× |
| `walk-loop` | 69.00 | 73.58 | 1.07× | 72.50 | 20.21 | 4.64 | 421.66 | 1.09× |
| `paths-2048` | 51.48 | 51.68 | 1.00× | 59.26 | 16.87 | 4.59 | 516.42 | 1.00× |
| `external` | 37.04 | 37.22 | 1.00× | 41.51 | 9.56 | 4.16 | 709.16 | 0.96× |
| `agent` | 44.89 | 45.66 | 1.02× | 49.07 | 12.38 | 4.38 | 606.35 | 1.00× |
| `echo-ready` | 7.69 | 12.41 | 1.61× | 10.04 | 2.11 | 2.09 | 3,129.31 | 1.43× |
| `print-double` | 7.78 | 12.20 | 1.57× | 9.94 | 2.06 | 2.27 | 2,905.32 | 1.34× |

## Reproduce the paired comparison

Use the [universal build instructions](../README.md#quick-start) in this checkout and in a separate checkout of [28d480e](https://github.com/JudeMurphy/JBash/tree/28d480eede5c09a4e5e41b3b747917680d16ace0). Set `CONTROL` to the absolute path of the second checkout’s `target/universal/jbash`. Provide a trusted GNU Bash 5.3.20 binary at `target/oracle/bash53`. Run from the current checkout.

The first two invocations produce the 48 combinations above. The others cover the rest of the README. Concatenate `loops.csv` and `loops-p.csv` under one header for [agent-loops.csv](../bench/results/agent-loops.csv). Collect the `jbash` and `compare` rows from all ten outputs under one header for [builtin-controls.csv](../bench/results/builtin-controls.csv). For workloads measured here with only two JBash builds, the README pairs these new timings with [separate competitor results](https://github.com/JudeMurphy/JBash/tree/28d480eede5c09a4e5e41b3b747917680d16ace0/bench/results) from the same Mac.

```sh
cargo build --locked --release --example bench
export JBASH=target/universal/jbash
target/release/examples/bench --compare "$CONTROL" \
  --shells jbash compare mac-bash gnu-bash zsh dash ksh --sessions 1 --repeats 13 \
  --cases noop-loop echo-loop print-loop test-loop cd-loop file-tests \
    walk-loop paths-2048 external agent echo-ready print-double > "target/loops.csv"
target/release/examples/bench --compare "$CONTROL" \
  --shells jbash compare mac-bash gnu-bash zsh dash ksh --sessions 8 16 30 --repeats 9 \
  --cases noop-loop echo-loop print-loop test-loop cd-loop file-tests \
    walk-loop paths-2048 external agent echo-ready print-double > "target/loops-p.csv"
target/release/examples/bench --compare "$CONTROL" \
  --shells jbash compare mac-bash gnu-bash zsh dash ksh --sessions 1 --repeats 13 \
  --cases fresh-home warm warm-print builtins parse expand \
    literals pipeline large names-small names log-small \
    log-medium log print-128 print-4096 print-8192 paths-128 \
    pairs-128 pairs-2048 pairs-8192 case-128 case-2048 case-8192 > "target/basic.csv"
target/release/examples/bench --compare "$CONTROL" \
  --shells jbash compare mac-bash gnu-bash zsh dash ksh --sessions 1 --repeats 13 \
  --cases names-large log-large > "target/extra.csv"
target/release/examples/bench --compare "$CONTROL" \
  --shells jbash compare --sessions 8 16 30 --repeats 9 \
  --cases warm warm-print print-128 print-8192 pairs-2048 pairs-8192 \
    case-2048 > "target/parallel.csv"
target/release/examples/bench --compare "$CONTROL" \
  --shells jbash compare mac-bash gnu-bash zsh dash ksh --sessions 1 --repeats 13 \
  --cases glob-all-4096 > "target/glob.csv"
target/release/examples/bench --compare "$CONTROL" \
  --shells jbash compare --sessions 1 --repeats 13 \
  --cases glob-128 glob-4096 glob-class-4096 glob-files-4096 glob-tree-64 glob-tree-512 > "target/globs.csv"
target/release/examples/bench --compare "$CONTROL" \
  --shells jbash compare --sessions 8 16 30 --repeats 9 \
  --cases glob-all-4096 > "target/glob-p.csv"
target/release/examples/bench --compare "$CONTROL" \
  --shells jbash compare --sessions 1 --repeats 5 \
  --cases append-indexed-128 append-indexed-1024 append-indexed-4096 append-indexed-8192 append-assoc-128 append-assoc-1024 \
    append-assoc-4096 append-assoc-8192 concat-128 concat-1024 test-log test-log-large \
    records-128 records-1024 bounds-1024 trim-64 trim-512 trim-1024 \
    trim-2048 trim-tail-1024 trim-multi-1024 batch-128 batch-1024 batch-4096 \
    batch-8192 batch-args-4096 batch-wide-4096 batch-join-4096 batch-16384 trim-4096 \
    concat-8192 records-16384 > "target/large.csv"
target/release/examples/bench --compare "$CONTROL" \
  --shells jbash compare gnu-bash --sessions 1 --repeats 13 \
  --cases progress-128 progress-1024 progress-4096 progress-8192 progress-12288 queue-4096 \
    distinct-4096 argc-4096 > "target/counts.csv"
```
