# M4 measurements

On December 24, 2026 the test host was an Apple M4 with 10 logical cores, 24 GiB RAM and macOS 26.6.2 (25G83). Rust 1.100.0 targeted `aarch64-apple-darwin` with `target-cpu=apple-m4`. The system shells were Bash 3.2.57, Zsh 5.9, Dash as shipped in 25G83, and Ksh 93u+ 2012-08-01. GNU Bash 5.3.20 was a private, checksum-verified [Homebrew Tahoe bottle](https://formulae.brew.sh/formula/bash) linked to Homebrew readline, gettext and ncurses. Library loading and signing differences are part of the startup results.

## Expansion follow-up

**Extracting a 64 KiB payload took 4.38 ms in JBash, 1,635.30 ms in macOS Bash and 1,673.49 ms in GNU Bash 5.3.20.** On this input the median speedup was 374× and 382× respectively, or 146× against the initial JBash release. With a 1 KiB payload macOS Bash finished first. The 100× target depends on the operation and input size.

Single-session wall time in milliseconds over 21 interleaved rounds. Columns show medians except for the marked p95. The [file cases](../bench/results/expansion.csv) and [largest rewrite](../bench/results/manifest-large.csv) include CPU time, peak RSS and all p95 values.

| Operation | JBash | JBash p95 | Initial JBash | macOS Bash | GNU Bash 5.3 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Extract 1 KiB from a data URI | 2.89 | 3.25 | 3.14 | 2.76 | 4.83 |
| Extract 64 KiB from a data URI | 4.38 | 5.11 | 638.94 | 1,635.30 | 1,673.49 |
| Rewrite 64 paths | 2.73 | 3.16 | 2.82 | 13.21 | 4.36 |
| Rewrite 320 paths | 3.17 | 4.07 | 3.27 | 952.82 | 5.22 |
| Rewrite 32,768 paths | 4.70 | 5.39 | 5.31 | — | 1,091.51 |
| Read and print 1,376,256 bytes | 3.99 | 4.16 | 4.10 | 28.87 | 26.86 |

Most of the advantage on the rewrite cases already existed. The new code cut the 32,768-path median by 11.5%. File reads now skip an intermediate pipe for a sole stdin redirect. On the read control median CPU time fell from 2.99 to 2.61 ms while peak RSS rose from 11.95 to 12.66 MiB. On the 64 KiB extraction JBash used 5.77 MiB peak RSS versus 2.69 MiB in macOS Bash.

Darwin `sample` at 1 ms put all 821 active samples in a regex search under `remove_largest_matching_prefix` while extracting a 64 KiB field repeatedly in the initial release. The interpreter was trying progressively shorter prefixes. For a single star and a plain delimiter, one directional search now finds the cut point. A second profile showed regex replacement work for plain text. Literal substitutions now use Rust string operations. The existing AArch64 classifier checks long unquoted literals. No new assembly was needed.

Each timed command launches a shell, reads a file with `$(<file)`, expands the variable and prints the result. The URI cases use `"${uri##*,}"` to extract a Base64 payload after the last comma. The reports use `"${paths//src/lib}"` to rewrite synthetic test paths. The read control prints the large report unchanged. Before timing, the harness independently constructs the exact expected bytes, including the final newline. Trials include startup and redirect output to the null device. The macOS Bash column omits the largest rewrite to bound runtime.

### Standard workloads

The [standard suite rerun](../bench/results/m4-followup.csv) covered 88,935 timed launches across 11 cases, four session counts and seven builds. Each cell had 21 batches. The short path-expansion case fell from 3.42 to 2.96 ms. macOS Bash took 2.01 ms. A warm `printf ready` took 2.43 ms versus 1.65 ms in macOS Bash. The builtin loop took 3.16 ms versus 1.98 ms. None of the 11 standard cases reached a 100× speedup.

Synthetic agent throughput in completed sequences per second follows the same method as the initial run. At 30 sessions JBash was 17% ahead of macOS Bash and 1.6% below the original JBash build in the same run. Small changes could reflect scheduling or thermal variation. These measurements show no general agent throughput improvement from the patch.

| Sessions | JBash | Initial JBash | macOS Bash | GNU Bash 5.3 | Zsh | Dash | Ksh |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 136.60 | 136.81 | 129.57 | 98.03 | 132.71 | 168.01 | 157.25 |
| 8 | 571.64 | 572.42 | 495.54 | 412.02 | 501.98 | 590.91 | 551.44 |
| 16 | 585.31 | 584.67 | 490.76 | 414.46 | 495.94 | 585.46 | 548.72 |
| 30 | 554.54 | 563.43 | 472.57 | 397.12 | 478.13 | 564.97 | 523.09 |

### Repeat the comparison

Use the same compiler and host for both release builds. The `compare` rows in these runs refer to the [initial JBash commit](https://github.com/JudeMurphy/JBash/commit/d136d0956efeca1eba5c14376f83fd1ac29dd620). To run without that control, omit `compare` and `--compare "$initial"`. Set `GNU_BASH` to a trusted GNU Bash 5.3 executable.

```sh
cargo build --locked --release
base=$(mktemp -d "$PWD/target/initial.XXXXXXXX")
git archive d136d0956efeca1eba5c14376f83fd1ac29dd620 | tar -x -C "$base"
(cd "$base" && cargo build --locked --release)
initial="$base/target/release/jbash"
/usr/bin/python3 bench/run.py --bash "$GNU_BASH" --sessions 1 --repeats 21 \
  --shells jbash mac-bash gnu-bash compare --compare "$initial" \
  --cases uri-small uri manifest-small manifest read-large
/usr/bin/python3 bench/run.py --bash "$GNU_BASH" --sessions 1 --repeats 21 \
  --shells jbash gnu-bash compare --compare "$initial" --cases manifest-large
/usr/bin/python3 bench/run.py --bash "$GNU_BASH" --sessions 1 8 16 30 --repeats 21 --cold 21 \
  --shells jbash mac-bash gnu-bash zsh dash ksh compare --compare "$initial"
```

## Initial release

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
