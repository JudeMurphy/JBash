<h1 align="center">
  <img src="docs/images/jbash.webp" width="100%" alt="JBash — Rust shell for macOS by Jude Murphy">
</h1>

<p align="center">
  <a href="#quick-start">Get started</a> ·
  <a href="#listing-files">List files</a> ·
  <a href="#agent-skill">Agent skill</a> ·
  <a href="#m4-benchmarks">Benchmarks</a> ·
  <a href="#verify">Verify</a>
</p>

**JBash is a Rust shell for Intel and Apple Silicon Macs.** Expand file patterns, pass paths to commands in batches and search logs from Bash-style scripts. Run it in [JTerm](#use-jbash-in-jterm) or give each [coding agent](#agent-skill) its own shell process.

| M4 MacBook Air | JBash median | Relative speed |
| --- | ---: | --- |
| [List 4,096 files with a glob](#listing-files) | **5.14 ms** | 35.05× GNU Bash · 1.27× macOS Bash · 0.61× Dash |
| [Batch 8,192 paths in pairs](#batching-paths) | **18.10 ms** | 169.36× GNU Bash |
| [128 queries on 32,768 log lines](#single-session) | **6.72 ms** | 105.63× GNU Bash · 29.46× Ksh |
| [Run the agent script, 30 sessions](#parallel-sessions) | **45.81 ms** | 1.38× GNU Bash · 0.96× Dash |

Times include startup. The glob test ran the shells in shuffled order. The other rows use separate runs on the same Mac. At [one session](#single-session), Dash ran the agent script in 5.79 ms and JBash took 7.35 ms.

**Experimental.** Try it alongside Bash. Check [tested features](#what-runs-today) and [known differences](docs/compatibility.md) before relying on it for a script.

## Quick start

The release targets macOS 11 or newer. Install the Xcode Command Line Tools and rustup. [Rust 1.100.0](rust-toolchain.toml) is pinned. Both architectures built and passed signature checks. Runtime tests used an M4 on macOS 26.6.2. Intel, earlier macOS versions and other Apple Silicon chips remain untested.

```sh
git clone https://github.com/JudeMurphy/JBash.git
cd JBash
cargo build --release --locked
target/release/jbash --version

# To build a single binary for both architectures
rustup target add aarch64-apple-darwin x86_64-apple-darwin
./scripts/release.sh
file target/universal/jbash
```

Extract filenames from an array, then pass a command through standard input.

```sh
target/release/jbash -c 'files=(src/main.rs src/cli.rs); printf "%s\n" "${files[@]##*/}"'
# main.rs
# cli.rs

printf '%s\n' 'echo "$1"' | target/release/jbash -s -- hello
# hello
```

Run a trusted script with `target/release/jbash path/to/script.sh arg1 arg2`. Use `-n` to check syntax without executing the script. Scripts launched directly still use the interpreter named in their shebang. You can also [link JBash into `~/.local/bin`](#optional-user-installation).

### Try an interactive session

Start with an isolated home directory and a minimal environment. Type `exit` to leave. Your default shell stays unchanged.

```sh
mkdir -p -m 700 target/demo
env -i HOME="$PWD/target/demo" PATH=/usr/bin:/bin TERM=xterm-256color \
  "$PWD/target/release/jbash" --noprofile --norc -i
```

JBash normally inherits its environment. Noninteractive startup can run `BASH_ENV`. Interactive shells may read `~/.bashrc` and login shells may read `/etc/profile` and a user profile. History defaults to `~/.jbash_history`. A startup file can override that setting.

## Agent skill

The [JBash skill](.agents/skills/jbash/SKILL.md) guides agents through scripts, loops, pipelines and exit codes on Intel and Apple Silicon Macs. It preserves explicit interpreters and project requirements. Use [JUtils](https://github.com/JudeMurphy/JUtils#git-and-agents) to read specific files and [JTerm](https://github.com/JudeMurphy/JTerm#agent-skill) for a visible session. The [Mac command guide](https://github.com/JudeMurphy/JUtils/blob/main/docs/agent-commands.md) shows how to choose a tool for file discovery, path checks and log inspection.

Codex and [Claude Code](https://code.claude.com/docs/en/skills) share the same instructions in this checkout. Both can select the skill automatically. To request it explicitly, use `$jbash` in Codex or type the following in Claude Code.

```text
/jbash Print the JBash version and list the tracked files.
```

[Install the JBash executable](#optional-user-installation) separately. The skill leaves your login shell unchanged.

### Claude Code across projects

From the checkout root, link the skill into your personal skills folder. Keep this checkout in place so the link stays valid.

```sh
mkdir -p "$HOME/.claude/skills" && ln -s "$PWD/.agents/skills/jbash" "$HOME/.claude/skills/"
```

### Codex across projects

From the checkout root, link the same skill into your Codex skills folder. Keep this checkout in place.

```sh
skills="${CODEX_HOME:-$HOME/.codex}/skills"
mkdir -p "$skills" && ln -s "$PWD/.agents/skills/jbash" "$skills/"
```

Skip the link if you already have a `jbash` skill there.

## What runs today

| Use | Tested features |
| --- | --- |
| Interactive terminal | Line editing, history, Tab completion, aliases, Ctrl-C, Ctrl-Z and `fg` |
| Bash scripts | Functions, indexed and associative arrays, loops, arithmetic, `[[ … ]]`, globbing and parameter expansion |
| Automation | Pipelines, `pipefail`, redirection, heredocs, command and process substitution, traps and PID waits |

Both the universal build and the scalar scanner build matched GNU Bash 5.3.20 in **1,280 comparisons each**. The [Rust test suite](examples/compat.rs) checks stdout, stderr, exit status and filesystem changes across 256 fixed cases and 1,024 generated cases. See the [compatibility matrix](docs/compatibility.md) before relying on JBash for a script.

## M4 benchmarks

The universal JBash binary ran natively on a 10-core M4 MacBook Air with 24 GiB of memory and macOS 26.6.2 (25G83) on December 25, 2026. The competing shells were macOS Bash 3.2.57, GNU Bash 5.3.20, Zsh 5.9, system Dash and Ksh 93u+ 2012-08-01.

Times are medians in milliseconds, including process startup. Each speedup divides the named shell’s time by JBash’s time for the same task. Below 1× means the named shell finished first.

### Single session

![JBash on Apple M4. Searching 32,768 log lines took macOS Bash 81.98×, GNU Bash 105.63×, Zsh 117.33×, Dash 117.17× and Ksh 29.46× as long as JBash. Listing 4,096 visible files with a shell glob took JBash 5.14 ms and GNU Bash 180.00 ms, a 35.05× speedup over 13 interleaved runs. Dash took 3.14 ms.](docs/images/shells.svg)

For 128 searches across 32,768 log lines, JBash took **6.72 ms**. Ksh, the fastest competitor, took **197.95 ms**. Dash led on a single literal at 0.89 ms to JBash’s 1.55 ms. The chart shows all five competitors. The single-session and parallel tables use the fastest competitor for each workload and session count.

<details>
<summary>All 31 single-session workloads</summary>

| Workload | JBash ms | Fastest rival ms | vs rival |
| --- | ---: | ---: | ---: |
| New home, no-op | 1.68 | Dash 0.97 | 0.58× |
| Warm no-op | 1.61 | Dash 0.92 | 0.57× |
| Print ready | 1.55 | Dash 0.89 | 0.58× |
| 100 loop iterations | 2.87 | Dash 1.08 | 0.37× |
| Syntax check | 2.29 | Dash 0.97 | 0.42× |
| 48 paired expansions | 2.66 | Dash 0.94 | 0.35× |
| 128 literal paths | 2.67 | Dash 0.96 | 0.36× |
| Three-stage pipeline | 4.63 | Dash 2.48 | 0.54× |
| Five external commands | 8.12 | Dash 6.11 | 0.75× |
| Run large script | 3.44 | Ksh 1.41 | 0.41× |
| Agent script | 7.35 | Dash 5.79 | 0.79× |
| 32 paths | 4.10 | Dash 2.77 | 0.68× |
| 512 paths | 6.50 | Dash 34.89 | **5.37×** |
| 1,024 paths | 10.27 | Dash 114.43 | **11.14×** |
| 128 log lines | 3.80 | Ksh 3.52 | 0.92× |
| 1,024 log lines | 3.92 | Ksh 9.32 | 2.38× |
| 4,096 log lines | 4.32 | Ksh 28.53 | **6.60×** |
| Print 128 arguments | 1.59 | Dash 0.90 | 0.57× |
| Print 4,096 arguments | 1.89 | Dash 1.78 | 0.94× |
| Print 8,192 arguments | 2.25 | Dash 2.62 | 1.16× |
| 1,024 calls to printf | 4.32 | Ksh 1.79 | 0.41× |
| Build 128 paths | 2.56 | Dash 1.03 | 0.40× |
| Build 2,048 paths | 5.98 | Ksh 2.03 | 0.34× |
| Format 64 pairs | 1.61 | Dash 0.90 | 0.56× |
| Format 1,024 pairs | 1.78 | Dash 1.20 | 0.67× |
| Format 4,096 pairs | 2.18 | Dash 2.09 | 0.96× |
| Filter 128 paths | 2.55 | Dash 1.03 | 0.40× |
| Filter 2,048 paths | 6.11 | Ksh 2.63 | 0.43× |
| Filter 8,192 paths | 16.24 | Ksh 7.24 | 0.45× |
| 1,024 file tests | 6.39 | Ksh 1.93 | 0.30× |
| 32,768 log lines | 6.72 | Ksh 197.95 | **29.46×** |

</details>

### Parallel sessions

Each session runs a fresh process. The [agent script](bench/cases.rs) searches and reads a generated source file, lists Rust paths, sorts them and counts lines. The benchmark measures shell commands without a live agent. See the [per-shell results](bench/results/parallel.csv).

The first three numeric columns show median time per JBash process. Each ratio uses the same number of concurrent sessions for both shells.

| Task | 8 sessions (ms) | 16 (ms) | 30 (ms) | vs rival at 8 | 16 | 30 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Warm no-op | 2.39 | 3.99 | 7.84 | 0.66× | 0.69× | 0.56× |
| Print ready | 2.52 | 4.10 | 7.66 | 0.64× | 0.67× | 0.56× |
| Print 128 arguments | 2.45 | 4.12 | 7.60 | 0.67× | 0.68× | 0.60× |
| Print 8,192 arguments | 3.38 | 5.85 | 10.92 | 1.23× | 1.10× | 0.99× |
| Format 1,024 pairs | 2.66 | 4.59 | 8.77 | 0.78× | 0.73× | 0.61× |
| Format 4,096 pairs | 3.11 | 5.54 | 12.23 | 1.04× | 0.94× | 0.71× |
| Agent script | 13.16 | 24.36 | 45.81 | 0.90× | 0.98× | 0.96× |
| Filter 2,048 paths | 19.95 | 36.54 | 65.79 | 0.20× | 0.17× | 0.19× |

### Listing files

From the JBash checkout, list the Rust files directly inside `src`. Replace the final `src` with a quoted directory path to inspect another folder.

```sh
target/release/jbash -c '
  shopt -s nullglob
  for file in "$1"/*.rs; do
    if [ -f "$file" ]; then printf "%s\n" "$file"; fi
  done
' inspect src
```

Quoting `"$1"` preserves spaces in the directory name. Leaving `*.rs` outside the quotes lets JBash expand it. With `nullglob`, an unmatched pattern produces no iterations. The `-f` test accepts symlinks to regular files.

For a known layout, try `"$1"/pkg-*/src/*.rs`. For recursive discovery, use `rg --files -g '*.rs'` to respect ignore rules or [JUtils find](https://github.com/JudeMurphy/JUtils#inspect-a-checkout) to include hidden and ignored files without following symlinks.

At 30 sessions, JBash completed **588.58 listings/s** with a **53.24 ms p95** per process. Dash led at **691.08 listings/s**. The [parallel results](bench/results/glob-parallel.csv) include throughput and memory. The table compares median time per process.

| Workload | JBash ms | vs macOS Bash | vs GNU Bash | Fastest rival ms | vs rival |
| --- | ---: | ---: | ---: | ---: | ---: |
| 128 files, `*.rs` | 3.01 | 0.72× | 3.59× | Dash 1.07 | 0.36× |
| 4,096 files, `*.rs` | 4.76 | 0.91× | 40.18× | Ksh 2.75 | 0.58× |
| 4,096 files, all | 5.14 | 1.27× | 35.05× | Dash 3.14 | 0.61× |
| 4,096 files, bracket pattern | 4.49 | 0.88× | 38.06× | Dash 2.73 | 0.61× |
| 4,096 files, `*.rs` then `-f` | 9.56 | 0.81× | 18.57× | Ksh 4.29 | 0.45× |
| 64 packages | 3.95 | 0.84× | 8.39× | Dash 1.94 | 0.49× |
| 512 packages | 9.76 | 1.03× | 22.62× | Dash 7.82 | 0.80× |
| 4,096 files, 8 sessions | 14.18 | 2.53× | 52.76× | Dash 11.63 | 0.82× |
| 4,096 files, 16 sessions | 26.25 | 2.37× | 53.21× | Dash 21.78 | 0.83× |
| 4,096 files, 30 sessions | 47.26 | 2.39× | 55.36× | Dash 39.86 | 0.84× |

The [single-session tests](bench/results/globs.csv) use the same five competitors. A quarter of the visible files end in `.rs`. Each package contains eight visible files. Each source directory includes a hidden Rust file. See the [benchmark scripts](docs/glob-traversal.md) and [GNU Bash differences](docs/compatibility.md) for `failglob` diagnostics, multibyte `?` matches and locale-specific sorting.

### Batching paths

Try the benchmark’s loop with four arguments. Quoting the slice keeps each path intact, including spaces.

```sh
target/release/jbash -c '
  files=("$@")
  for ((i=0; i<${#files[@]}; i+=2)); do
    printf "%s:%s\n" "${files[@]:i:2}"
  done
' pairs "src/my file.rs" "out/my file.rs" src/lib.rs out/lib.rs
```

JBash copies only the requested items. The other benchmarks slice positional arguments, process 16 files at a time or join each pair with `IFS=:`.

| Workload | JBash ms | GNU Bash ms | vs GNU Bash |
| --- | ---: | ---: | ---: |
| 128 paths | 3.02 | 4.99 | 1.65× |
| 1,024 paths | 5.05 | 53.63 | 10.63× |
| 4,096 paths | 11.60 | 781.56 | 67.37× |
| 8,192 paths | 18.10 | 3,065.93 | 169.36× |
| Positional, 4,096 paths | 10.25 | 1,196.71 | 116.70× |
| 16 at a time, 4,096 paths | 4.63 | 106.42 | 22.98× |
| Joined, 4,096 paths | 11.75 | 631.38 | 53.75× |

Each shell ran once to warm up and five times in separate runs. At 16,384 paths, JBash took **32.38 ms**. GNU Bash exceeded the 10-second preflight deadline at that size, so the GNU Bash comparison is unmeasured. See the [seven matched comparisons](bench/results/batches.csv) and [batching script](docs/array-batching.md).

### Reporting progress

For each source path, the script prints its position, the total file count and the path. JBash reads `${#files[@]}` directly from the array. Three variations count a growing queue, track distinct paths with an associative array or count positional arguments.

| Workload | JBash ms | GNU Bash ms | vs GNU Bash |
| --- | ---: | ---: | ---: |
| 128 paths | 3.15 | 4.46 | 1.41× |
| 1,024 paths | 6.01 | 8.54 | 1.42× |
| 4,096 paths | 16.27 | 20.38 | 1.25× |
| 8,192 paths | 29.29 | 36.54 | 1.25× |
| 12,288 paths | 43.48 | 51.65 | 1.19× |
| Growing queue, 4,096 paths | 19.29 | 22.76 | 1.18× |
| Distinct count, 4,096 paths | 20.49 | 21.27 | 1.04× |
| Argument count, 4,096 paths | 18.88 | 18.27 | 0.97× |

The [eight workloads](bench/results/counts.csv) used one warm-up and five measured runs per shell. The runner verified all output bytes before timing. See [how JBash counts paths](docs/array-counts.md).

### Trimming build output

The script reads a build log, removes a diagnostics block with `${report#BEGIN_DIAGNOSTICS*END_DIAGNOSTICS}` and prints the remaining status. JBash [searches the markers in order](vendor/brush-core/src/patterns.rs). The suffix case puts the status first. The two-star case also checks for an intermediate summary marker.

| Workload | JBash ms | GNU Bash ms | vs GNU Bash |
| --- | ---: | ---: | ---: |
| Prefix, 64 rows | 2.52 | 5.76 | 2.29× |
| Prefix, 512 rows | 2.62 | 106.50 | 40.65× |
| Prefix, 1,024 rows | 2.55 | 401.05 | 157.08× |
| Prefix, 2,048 rows | 2.44 | 1,420.45 | 583.18× |
| Suffix, 1,024 rows | 2.43 | 12.92 | 5.32× |
| Two stars, 1,024 rows | 2.59 | 306.41 | 118.29× |

The [six comparisons](bench/results/trim.csv) used one warm-up and five measured runs per shell. In a [separate control run](bench/results/glob-controls.csv), JBash processed 4,096 rows in **2.47 ms**.

### Reading fixed-width records

JBash read an 8 MiB manifest and printed all 16,384 IDs in **45.54 ms**. Each iteration copies the eight requested bytes from a 512-byte ASCII record. The optional check compares the record offset with `${#data}` before each read. JBash counts bytes for scalar lengths. [GNU Bash can count characters instead](docs/compatibility.md) in UTF-8 locales.

| Records | JBash ms | GNU Bash ms | vs GNU Bash |
| --- | ---: | ---: | ---: |
| 128 | 3.19 | 20.28 | 6.36× |
| 1,024 | 5.52 | 981.40 | 177.66× |
| 1,024 with length check | 6.78 | 989.53 | 146.05× |

Each shell ran five times after one warm-up, using the same inputs in separate runs. GNU Bash exceeded the 10-second preflight deadline at 4,096 records. See [the workload design](docs/records.md) and [matched GNU Bash data](bench/results/records-gnu.csv).

### Building reports and searching logs

JBash grows ordinary strings in place for repeated assignments like `report="$report$part"`. In a separate five-run check, building an 8 MiB report took **11.19 ms** with a peak of **39.34 MiB**. GNU Bash’s 4 MiB string test exceeded the 10-second preflight deadline. The table reports matched results through 1 MiB.

| Workload | JBash ms | GNU Bash ms | vs GNU Bash |
| --- | ---: | ---: | ---: |
| Build 128 KiB in a string | 3.30 | 41.38 | 12.53× |
| Build 1 MiB in a string | 3.85 | 2,235.08 | 580.62× |
| Search 4,096 lines with `[[ ]]` | 5.04 | 66.40 | 13.17× |
| Search 32,768 lines with `[[ ]]` | 7.34 | 504.11 | 68.64× |

The array version appends 1 KiB chunks to a single element, then prints the entire report. [JBash reuses the string’s capacity](vendor/brush-core/src/variables.rs). The 8 MiB associative array case used **40.31 MiB** of peak resident memory.

| Array | Output | JBash ms | GNU Bash ms | vs GNU Bash |
| --- | ---: | ---: | ---: | ---: |
| Indexed | 128 KiB | 3.85 | 6.96 | 1.81× |
| Indexed | 1 MiB | 5.31 | 88.39 | 16.65× |
| Indexed | 4 MiB | 10.49 | 1,373.63 | 130.98× |
| Indexed | 8 MiB | 13.94 | 5,431.11 | 389.53× |
| Associative | 128 KiB | 2.68 | 6.69 | 2.50× |
| Associative | 1 MiB | 4.28 | 87.10 | 20.33× |
| Associative | 4 MiB | 7.34 | 1,254.72 | 171.03× |
| Associative | 8 MiB | 11.95 | 5,480.42 | 458.50× |

Both tables compare JBash with GNU Bash 5.3.20 in one session. System Bash 3.2 lacks associative arrays. Each test checks output byte for byte, then performs one warm-up and five timed runs per size.

[Single-session data](bench/results/basics.csv) · [Parallel data](bench/results/parallel.csv) · [Strings and searches](bench/results/scalars.csv) · [Array data](bench/results/assembly.csv)

### How to reproduce

When refreshing results, replace the headline timings, tables and chart together using only the current release and its matched competitors.

The [Rust runner](examples/bench.rs) runs these [workloads](bench/cases.rs) with persistent worker threads. It launches each shell with `posix_spawn` and collects resource usage with `wait4`. Glob comparisons interleave JBash, a control build and five competing shells. The other 67 workloads pair fresh JBash timings with the same day’s [six-shell and GNU Bash tests](https://github.com/JudeMurphy/JBash/tree/5c505027962a0b9c0c9240e1502bb88bd6b66bff/bench/results), [fixed-width runs](https://github.com/JudeMurphy/JBash/blob/fc694ec421fcb4bfd703ec249dbe6387b4ed3da5/bench/results/records-gnu.csv), [build-log runs](https://github.com/JudeMurphy/JBash/blob/54399afbccc5e7400f305a55cfff255889cc3e2c/bench/results/trim.csv), [progress runs](https://github.com/JudeMurphy/JBash/blob/4fe43494e6b2a87b99b2eec9062a7e7fa8c65570/bench/results/counts.csv) and [batching runs](https://github.com/JudeMurphy/JBash/blob/f9af4d49d0105ff3f38fcd874a89099f79e0066e/bench/results/batches.csv). They used the same M4, inputs, scripts, sample counts and concurrency. Separate runs can be sensitive to changes in machine load. The commands below measure all listed shells together.

The runner checks output, diagnostics and exit status before timing and shuffles shell order each round with OS caches enabled. The six-shell tests use one warm-up and 13 measured batches at one session or nine at higher concurrency. Fresh-home runs use five new home directories without a warm-up. CSVs include p95 latency, CPU time and peak RSS.

Each shell gets the same scripts and fixtures. The agent script checks, searches and reads source, enumerates paths, sorts and counts lines. The three argument tests call `printf '%s\n' "$@"` once. The loop calls it once per path. The build tests expand `"$root/$p.$ext"` inside a loop. Pair formatting uses `printf '%s:%s\n' "$@"` with two arguments per record. The filters use `case` to select Rust and Python source paths, then print each match. File tests check 1,024 existing and missing paths. Log searches make 128 literal queries per file with 64 hits and 64 misses. Timed output goes to `/dev/null`, so these numbers exclude terminal rendering.

<details>
<summary>Run the benchmarks</summary>

Build the universal release above and provide a trusted GNU Bash 5.3.20 at `target/oracle/bash53`.

```sh
cargo build --locked --release --example bench
export JBASH=target/universal/jbash
target/release/examples/bench \
  --shells jbash mac-bash gnu-bash zsh dash ksh --sessions 1 --repeats 13 \
  --cases fresh-home warm warm-print builtins parse expand literals pipeline external large \
  agent names-small names names-large log-small log-medium log print-128 print-4096 print-8192 print-loop \
  paths-128 paths-2048 pairs-128 pairs-2048 pairs-8192 \
  case-128 case-2048 case-8192 file-tests log-large >target/single.csv
target/release/examples/bench \
  --shells jbash mac-bash gnu-bash zsh dash ksh --sessions 8 16 30 --repeats 9 \
  --cases warm warm-print print-128 print-8192 pairs-2048 pairs-8192 agent case-2048 >target/parallel.csv
target/release/examples/bench \
  --shells jbash gnu-bash --sessions 1 --repeats 5 \
  --cases append-indexed-128 append-indexed-1024 append-indexed-4096 append-indexed-8192 \
  append-assoc-128 append-assoc-1024 append-assoc-4096 append-assoc-8192 >target/assembly.csv
target/release/examples/bench \
  --shells jbash gnu-bash --sessions 1 --repeats 5 \
  --cases concat-128 concat-1024 test-log test-log-large >target/scalars.csv
target/release/examples/bench \
  --shells jbash gnu-bash --sessions 1 --repeats 5 \
  --cases records-128 records-1024 bounds-1024 >target/records-gnu.csv
target/release/examples/bench \
  --shells jbash gnu-bash --sessions 1 --repeats 5 \
  --cases trim-64 trim-512 trim-1024 trim-2048 trim-tail-1024 trim-multi-1024 >target/trim.csv
target/release/examples/bench \
  --shells jbash gnu-bash --sessions 1 --repeats 5 \
  --cases progress-128 progress-1024 progress-4096 progress-8192 progress-12288 \
  queue-4096 distinct-4096 argc-4096 >target/counts.csv
target/release/examples/bench \
  --shells jbash gnu-bash --sessions 1 --repeats 5 \
  --cases batch-128 batch-1024 batch-4096 batch-8192 batch-args-4096 \
  batch-wide-4096 batch-join-4096 >target/batches.csv
target/release/examples/bench \
  --shells jbash mac-bash gnu-bash zsh dash ksh --sessions 1 --repeats 13 \
  --cases glob-128 glob-4096 glob-all-4096 glob-class-4096 glob-files-4096 \
  glob-tree-64 glob-tree-512 >target/globs.csv
target/release/examples/bench \
  --shells jbash mac-bash gnu-bash zsh dash ksh --sessions 8 16 30 --repeats 9 \
  --cases glob-all-4096 >target/glob-parallel.csv
```

</details>

## Inside JBash

A plain noninteractive `-c` can print a bare literal or a single-quoted string format with `"$@"` without constructing a shell session. Startup hooks, imported functions, redirects, shell options and complex commands still take the interpreter path. If the environment omits the shell or home directory, JBash can read the account record by UID without a second lookup by name.

JBash parses and executes commands itself. GNU Bash serves as a test oracle. The interpreter embeds a patched [Brush core](vendor/brush-core), the [Brush](https://github.com/reubeno/brush) parser and builtins, and a VT terminal editor.

- **Rust SIMD.** The [literal scanner](vendor/brush-core/src/literal.rs) uses NEON on Apple Silicon and checks for SSSE3 on Intel. Short inputs and unsupported CPUs take a scalar path. Use `--features rust-scan` to force scalar scanning.
- **Strings and paths.** [Simple printf formats](src/printf.rs) stream repeated string fields and separators through a bounded buffer after builtin lookup and redirection. A whole quoted `"$@"` preserves the original argument boundaries directly. The [expander](vendor/brush-core/src/expansion.rs) joins ordinary variables inside double quotes, reads positional arguments and trims literal prefixes or suffixes without building a pattern. It can read a scalar’s length or copy only the requested part of an ASCII string. It also counts array elements and selects ranges of positional arguments and indexed arrays directly. Complex arithmetic, Unicode string slices and substitutions use the general expander.
- **Faster decisions.** The [interpreter](vendor/brush-core/src/interp.rs) can inspect a string in `case` or `[[ ]]` without copying it. Simple patterns such as `src/*.rs` match directly. Compound patterns, case folding and fallthrough use the general matcher. [File tests](src/condition.rs) check the filesystem after builtin resolution, without reusing old results.
- **Fewer process launches.** Builtins run inside the shell. Eligible external commands use macOS `posix_spawnp`. Commands that need descriptor remapping or foreground terminal control follow the general execution path.
- **Behavior checked against Bash.** The [test harness](examples/compat.rs) gives both shells identical synthetic inputs in separate directories. [Native tests](tests/native.rs) exercise 10,000 parser inputs and compare the two scanners byte by byte. [System tests](tests/system.rs) exercise job control, cancellation and descriptor cleanup.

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

### Use JBash in JTerm

[JTerm](https://github.com/JudeMurphy/JTerm) starts each local session in a Zsh login shell. The optional [JTerm startup rule](integrations/jterm.zsh) lets Zsh load your usual tool paths, then switches to JBash. Your account login shell, existing tabs and nested Zsh sessions stay unchanged.

After installing `~/.local/bin/jbash`, run these commands from the JBash checkout. They create a dedicated JBash startup file if needed and add one line to `~/.zlogin`.

```zsh
mkdir -p "$HOME/.config/jbash"
touch "$HOME/.config/jbash/interactive"
install -m 600 integrations/jterm.zsh "$HOME/.config/jbash/jterm.zsh"
line='[[ -r "$HOME/.config/jbash/jterm.zsh" ]] && source "$HOME/.config/jbash/jterm.zsh"'
grep -Fqx "$line" "$HOME/.zlogin" 2>/dev/null || printf '\n%s\n' "$line" >> "$HOME/.zlogin"
```

Press **⌘T** in JTerm and run `ps -p $$ -o comm=`. The path should end in `/.local/bin/jbash`. Put any JBash-specific aliases or functions in `~/.config/jbash/interactive`.

To switch new tabs back to Zsh, remove the line referencing `jterm.zsh` from `~/.zlogin`. You can then delete `~/.config/jbash/jterm.zsh`.

## Verify

Build the universal binary first. Set `GNU_BASH` to a trusted GNU Bash 5.3 executable, or omit `--bash "$GNU_BASH"` to use `target/oracle/bash53`. The Rust tests use temporary directories inside `target`, controlled environments and synthetic inputs. Run them without elevated privileges. On a busy machine, add `--jobs 1` to compare one pair of shells at a time.

```sh
cargo fmt --check
cargo clippy --locked --release --all-targets -- -D warnings
export JBASH=target/universal/jbash
cargo test --locked --release
cargo build --locked --release --example compat
target/release/examples/compat --bash "$GNU_BASH" --fuzz 1024

# Check the same cases with the portable scanner.
cargo test --locked --release --features rust-scan --test native
cargo build --locked --release --features rust-scan
JBASH=target/release/jbash target/release/examples/compat --bash "$GNU_BASH" --fuzz 1024
cargo build --locked --release
```

---

<p align="center">
  <a href="https://github.com/JudeMurphy">Jude Murphy</a> &nbsp; / &nbsp;
  <a href="https://github.com/JudeMurphy/JTerm">JTerm</a> ·
  <strong>JBash</strong> ·
  <a href="https://github.com/JudeMurphy/JUtils">JUtils</a>
</p>
