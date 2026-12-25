# M4 measurements

On December 24, 2026 the test host was an Apple M4 with 10 logical cores, 24 GiB RAM and macOS 26.6.2 (25G83). Rust 1.100.0 targeted `aarch64-apple-darwin` with `target-cpu=apple-m4`. The system shells were Bash 3.2.57, Zsh 5.9, Dash as shipped in 25G83, and Ksh 93u+ 2012-08-01. GNU Bash 5.3.20 was a private, checksum-verified [Homebrew Tahoe bottle](https://formulae.brew.sh/formula/bash) linked to Homebrew readline, gettext and ncurses. Library loading and signing differences are part of the startup results.

## What was faster

With 30 sessions, JBash completed 590 synthetic agent sequences per second, ahead of macOS Bash at 504 and GNU Bash at 421. Dash completed 598. At one session JBash paid more for general startup, builtins and expansions than macOS Bash. The narrow no-op result cannot predict script performance.

### Single-session wall time

Medians in milliseconds. [All 264 results](../bench/results/m4.csv) include p95, CPU, RSS and throughput for every combination.

| Input | JBash | macOS Bash | GNU Bash | Zsh | Dash | Ksh |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Fresh home, `:` | 1.67 | 1.80 | 4.04 | 2.00 | 0.95 | 1.17 |
| Warm `:` | 1.61 | 1.71 | 4.04 | 1.86 | 0.90 | 1.11 |
| Warm `printf ready` | 2.43 | 1.64 | 3.98 | 1.89 | 0.93 | 1.10 |
| 100 builtin loop iterations | 3.05 | 1.98 | 4.21 | 2.03 | 1.11 | 1.18 |
| Parse 514 lines | 2.21 | 2.01 | 4.21 | 2.34 | 1.00 | 1.23 |
| Parameter expansion | 3.18 | 1.85 | 4.14 | 1.99 | 1.03 | 1.22 |
| 128 literal arguments | 2.56 | 1.82 | 4.08 | 1.95 | 0.99 | 1.13 |
| Three-stage pipeline | 3.85 | 3.39 | 6.03 | 3.65 | 2.50 | 2.81 |
| Five external commands | 7.20 | 7.60 | 10.21 | 7.79 | 6.23 | 6.61 |
| Execute 514 lines | 3.90 | 2.83 | 5.18 | 2.67 | 1.41 | 1.45 |
| Synthetic agent sequence | 7.17 | 7.64 | 10.00 | 7.59 | 5.86 | 6.29 |

### JBash agent sequence

The shell tests for a synthetic source file, searches for functions, reads selected lines, lists files in sorted order and counts lines. These are fixed local commands. Actual Claude Code and Codex sessions were not instrumented.

| Sessions | Median ms | p95 ms | Median CPU ms | Highest RSS MiB | Sessions/s |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 7.17 | 7.62 | 6.74 | 5.17 | 139.39 |
| 8 | 12.89 | 13.88 | 11.41 | 5.23 | 580.32 |
| 16 | 26.44 | 36.15 | 12.88 | 5.23 | 556.49 |
| 30 | 46.07 | 50.73 | 13.07 | 5.23 | 590.38 |

## Method

1. [The driver](../bench/run.py) preflights identical inputs for status zero, matching stdout and empty stderr. It uses a temporary working directory, a controlled environment, `LC_ALL=C`, system tools and no user startup files. Zsh gets `-f`. Timed runs redirect standard streams to the null device.
2. Persistent Python worker processes launch one native shell each with `os.posix_spawn` and collect it with `wait4`. The parent releases each batch over local sockets. The clock starts just before spawn and ends after reap. Launches can be staggered by the OS. Session count is the requested batch width.
3. Each case has 21 timed batches per shell and width, 76,230 timed shells in total. A seeded shuffle changes shell order every round. Warm cases discard one additional batch. Per-session medians and nearest-rank p95 pool all observations for a cell. Throughput is the median of batch size divided by time from earliest start to last completion.
4. CPU is Darwin's reported user plus system time for the reaped PID. RSS is the reported maximum resident size in bytes converted to MiB. Child accounting and replacement of the shell by the final command can affect these figures. They do not measure simultaneous process-tree memory. No background-load correction, thermal control or confidence intervals were applied.
5. `fresh-home` creates an empty home per batch, with OS caches unconstrained. A copied system executable was killed on launch during a cold-image experiment. No cache flush, reboot or security changes were performed. **Boot-cold results remain unavailable.** `--cases first-launch --sessions 1` measures one unprimed invocation per selected shell. To collect boot-cold data use independent fresh boots and record the boot state. The mode itself cannot guarantee cold caches.

## Profiling and decisions

- Darwin `sample` at 1 ms showed `fork`, allocator locking and parent-side reads during repeated external launches. Skipping an empty file-descriptor hook allowed Rust's Darwin process backend to use `posix_spawnp`, confirmed by resampling. Descriptor mappings, session leadership and foreground handoff retain the general path. In [41 interleaved trials](../bench/results/baseline.csv) the five-command median fell from 8.63 to 7.10 ms. The comparison binary was the first working release before the combined changes, so this does not isolate the hook.
- The literal loop profile spent time in word splitting and pathname expansion. Simple ASCII words now bypass both after classification. The scanner covers 32-byte blocks using AArch64 NEON table lookups. On [21 alternating rounds](../bench/results/scan.txt), 64-byte classification took 1.75 ns median versus 17.33 ns with optimized scalar Rust. Values in the file are median/p95, Rust then dispatched code. Both use scalar logic under 32 bytes.
- In [101 paired workload rounds](../bench/results/scalar.csv), 128 typical path arguments took 2.62 versus 2.64 ms. That difference is too small to infer a general improvement. In [41 long-word stress rounds](../bench/results/words.csv), 256 iterations of four 4 KiB literal arguments took 3.20 versus 4.17 ms, with p95 of 3.58 versus 4.57 ms. This measured case justified retaining the assembly. The `compare` column identifies the scalar build in both files.
- Accepted trivial status commands can skip the runtime. `-n` runs the parser without evaluating commands. [ThinLTO](../bench/results/lto.csv) showed mixed changes in 41 rounds, so the default profile stays unchanged. Here `compare` identifies the ThinLTO build.

## Reproduce

Use a trusted GNU Bash executable and run from the repository root. Preserve the scalar binary before restoring the default build.

```sh
cargo build --locked --release --features rust-scan
cp target/release/jbash target/scalar
cargo build --locked --release
/usr/bin/python3 bench/run.py --bash "$GNU_BASH" --repeats 21 --cold 21 >target/results.csv
/usr/bin/python3 bench/run.py --shells jbash compare --compare target/scalar \
  --sessions 1 --cases long-words --repeats 41
rustc --edition 2024 -C opt-level=3 -C target-cpu=apple-m4 bench/scan.rs -o target/scan
target/scan
```

For a targeted run select `--cases warm warm-print agent --sessions 1 30`. The harness uses only standard Python libraries. The historical baseline and ThinLTO experiments are separate from the six-shell comparison.
