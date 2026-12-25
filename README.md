<h1 align="center">
  <img src="docs/images/jbash.webp" width="100%" alt="JBash — Rust shell for macOS by Jude Murphy">
</h1>

<p align="center">
  <a href="#quick-start">Get started</a> ·
  <a href="#listing-files">List files</a> ·
  <a href="#search-one-file-for-several-terms">Search a file</a> ·
  <a href="#agent-skill">Agent skill</a> ·
  <a href="#m4-benchmarks">Benchmarks</a> ·
  <a href="#verify">Verify</a>
</p>

**JBash is a Rust shell for Intel and Apple Silicon Macs.** Use Bash-style scripts to [list source files](#listing-files), [format paths in pairs](#batching-paths) or [search a log for many terms](#search-one-file-for-several-terms). Run it in [JTerm](#use-jbash-in-jterm) or give each [coding agent](#agent-skill) its own shell process.

| M4 MacBook Air | JBash median | Relative speed |
| --- | ---: | --- |
| [List 4,096 files with a glob](#listing-files) | **5.17 ms** | 38.43× GNU Bash · 1.34× macOS Bash · 0.61× Dash |
| [Format 4,096 pairs of paths](#batching-paths) | **17.21 ms** | 178.13× GNU Bash |
| [128 literal queries on 32,768 log lines](#single-session) | **6.49 ms** | 109.44× GNU Bash · 30.52× Ksh |
| [Run the agent script, 30 sessions](#parallel-sessions) | **41.49 ms** | 1.52× GNU Bash · 1.06× Dash |

Times include startup. The glob test ran the shells in shuffled order. The other rows use separate runs on the same Mac. At [one session](#single-session), Dash ran the agent script in 5.79 ms and JBash took 6.59 ms.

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

### Search one file for several terms

Load a small text file once and check each literal with `case`. Run this from the JBash checkout.

```sh
target/release/jbash -c '
  text=$(/bin/cat "$1") || exit 1
  shift
  for term in "$@"; do
    case "$text" in *"$term"*) printf "%s\n" "$term" ;; esac
  done
' search src/main.rs "fn main(" "fn usage(" "fn run("
```

The result lists `fn main(` and `fn run(` in query order. Quoting `"$term"` keeps pattern characters literal. The [log benchmark](#single-session) uses this loop with 64 hits and 64 misses. For matching lines, binary data or files too large to hold in a shell variable, use a streaming search such as `grep -F`.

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

Both the universal build and the scalar scanner build matched GNU Bash 5.3.20 in **1,286 comparisons each**. The [Rust test suite](examples/compat.rs) checks stdout, stderr, exit status and filesystem changes across 262 fixed cases and 1,024 generated cases. See the [compatibility matrix](docs/compatibility.md) before relying on JBash for a script.

## M4 benchmarks

The universal JBash binary ran natively on a 10-core M4 MacBook Air with 24 GiB of memory and macOS 26.6.2 (25G83) on December 25, 2026. The competing shells were macOS Bash 3.2.57, GNU Bash 5.3.20, Zsh 5.9, system Dash and Ksh 93u+ 2012-08-01.

Times are medians in milliseconds, including process startup. Each speedup divides the named shell’s time by JBash’s time for the same task. Below 1× means the named shell finished first.

### Single session

![JBash on Apple M4. Searching 32,768 log lines took macOS Bash 84.94×, GNU Bash 109.44×, Zsh 121.56×, Dash 121.40× and Ksh 30.52× as long as JBash. Listing 4,096 visible files with a shell glob took JBash 5.17 ms and GNU Bash 198.65 ms, a 38.43× speedup over 13 interleaved runs. Dash took 3.15 ms.](docs/images/shells.svg)

For 128 searches across 32,768 log lines, JBash took **6.49 ms**. Ksh, the fastest competitor, took **197.95 ms**. Dash led on a single literal at 0.89 ms to JBash’s 1.55 ms. The chart shows all five competitors. The single-session and parallel tables use the fastest competitor for each workload and session count.

<details>
<summary>All 31 single-session workloads</summary>

| Workload | JBash ms | Fastest rival ms | vs rival |
| --- | ---: | ---: | ---: |
| New home, no-op | 1.63 | Dash 0.97 | 0.60× |
| Warm no-op | 1.53 | Dash 0.92 | 0.60× |
| Print ready | 1.55 | Dash 0.89 | 0.58× |
| 100 loop iterations | 2.75 | Dash 1.08 | 0.39× |
| Syntax check | 2.10 | Dash 0.97 | 0.46× |
| 48 paired expansions | 2.40 | Dash 0.94 | 0.39× |
| 128 literal paths | 2.46 | Dash 0.96 | 0.39× |
| Three-stage pipeline | 3.37 | Dash 2.48 | 0.74× |
| Five external commands | 6.67 | Dash 6.11 | 0.92× |
| Run large script | 3.15 | Ksh 1.41 | 0.45× |
| Agent script | 6.59 | Dash 5.79 | 0.88× |
| 32 paths | 3.56 | Dash 2.77 | 0.78× |
| 512 paths | 6.17 | Dash 34.89 | **5.66×** |
| 1,024 paths | 9.87 | Dash 114.43 | **11.60×** |
| 128 log lines | 3.57 | Ksh 3.52 | 0.98× |
| 1,024 log lines | 3.73 | Ksh 9.32 | 2.50× |
| 4,096 log lines | 4.71 | Ksh 28.53 | **6.06×** |
| Print 128 arguments | 1.67 | Dash 0.90 | 0.54× |
| Print 4,096 arguments | 1.99 | Dash 1.78 | 0.89× |
| Print 8,192 arguments | 2.32 | Dash 2.62 | 1.13× |
| 1,024 calls to printf | 4.10 | Ksh 1.79 | 0.44× |
| Build 128 paths | 2.48 | Dash 1.03 | 0.42× |
| Build 2,048 paths | 5.73 | Ksh 2.03 | 0.35× |
| Format 64 pairs | 1.59 | Dash 0.90 | 0.57× |
| Format 1,024 pairs | 1.71 | Dash 1.20 | 0.70× |
| Format 4,096 pairs | 2.16 | Dash 2.09 | 0.97× |
| Filter 128 paths | 2.50 | Dash 1.03 | 0.41× |
| Filter 2,048 paths | 5.64 | Ksh 2.63 | 0.47× |
| Filter 8,192 paths | 15.44 | Ksh 7.24 | 0.47× |
| 1,024 file tests | 6.09 | Ksh 1.93 | 0.32× |
| 32,768 log lines | 6.49 | Ksh 197.95 | **30.52×** |

</details>

### Parallel sessions

Each session runs a fresh process. The [agent script](bench/cases.rs) searches and reads a generated source file, lists Rust paths, sorts them and counts lines. The benchmark measures shell commands without a live agent. See the [per-shell results](bench/results/parallel.csv).

The first three numeric columns show median time per JBash process. Each ratio uses the same number of concurrent sessions for both shells.

| Task | 8 sessions (ms) | 16 (ms) | 30 (ms) | vs rival at 8 | 16 | 30 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Warm no-op | 2.46 | 4.31 | 6.77 | 0.64× | 0.64× | 0.65× |
| Print ready | 2.46 | 4.28 | 6.93 | 0.65× | 0.64× | 0.61× |
| Print 128 arguments | 2.37 | 4.22 | 7.03 | 0.69× | 0.66× | 0.65× |
| Print 8,192 arguments | 3.24 | 5.43 | 9.30 | 1.28× | 1.19× | 1.16× |
| Format 1,024 pairs | 2.60 | 4.49 | 7.32 | 0.79× | 0.75× | 0.74× |
| Format 4,096 pairs | 3.21 | 5.33 | 9.19 | 1.01× | 0.97× | 0.95× |
| Agent script | 12.53 | 23.42 | 41.49 | 0.95× | 1.02× | 1.06× |
| Filter 2,048 paths | 19.23 | 36.20 | 64.67 | 0.21× | 0.17× | 0.19× |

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

At 30 sessions, JBash completed **541.16 listings/s** with a **56.17 ms p95** per process. Dash led at **691.08 listings/s**. The [parallel results](bench/results/glob-parallel.csv) include throughput and memory. The table compares median time per process.

| Workload | JBash ms | vs macOS Bash | vs GNU Bash | Fastest rival ms | vs rival |
| --- | ---: | ---: | ---: | ---: | ---: |
| 128 files, `*.rs` | 3.03 | 0.71× | 3.69× | Dash 1.16 | 0.38× |
| 4,096 files, `*.rs` | 4.68 | 0.91× | 40.65× | Dash 2.81 | 0.60× |
| 4,096 files, all | 5.17 | 1.34× | 38.43× | Dash 3.15 | 0.61× |
| 4,096 files, bracket pattern | 4.22 | 0.90× | 40.67× | Dash 2.71 | 0.64× |
| 4,096 files, `*.rs` then `-f` | 9.02 | 0.84× | 19.50× | Ksh 4.26 | 0.47× |
| 64 packages | 3.40 | 0.81× | 9.33× | Dash 1.85 | 0.54× |
| 512 packages | 9.90 | 1.03× | 22.58× | Dash 7.89 | 0.80× |
| 4,096 files, 8 sessions | 14.96 | 2.40× | 50.00× | Dash 11.63 | 0.78× |
| 4,096 files, 16 sessions | 26.71 | 2.33× | 52.30× | Dash 21.78 | 0.82× |
| 4,096 files, 30 sessions | 50.38 | 2.24× | 51.93× | Dash 39.86 | 0.79× |

The [single-session tests](bench/results/globs.csv) use the same five competitors. A quarter of the visible files end in `.rs`. Each package contains eight visible files. Each source directory includes a hidden Rust file. See the [benchmark scripts](docs/glob-traversal.md) and [GNU Bash differences](docs/compatibility.md) for `failglob` diagnostics, multibyte `?` matches and locale-specific sorting.

### Batching paths

The 8,192-argument benchmark slices an array two entries at a time and prints 4,096 colon-separated pairs. It measures argument handling and formatting. The shell never opens the named files.

```sh
target/release/jbash -c '
  files=("$@")
  for ((i=0; i<${#files[@]}; i+=2)); do
    printf "%s:%s\n" "${files[@]:i:2}"
  done
' pairs "src/my file.rs" "out/my file.rs" src/lib.rs out/lib.rs
```

The quoted slice copies only the requested items and preserves spaces. The example prints two lines.

```text
src/my file.rs:out/my file.rs
src/lib.rs:out/lib.rs
```

The other benchmarks slice positional arguments, format 16 paths at a time or join each pair with `IFS=:`.

| Workload | JBash ms | GNU Bash ms | vs GNU Bash |
| --- | ---: | ---: | ---: |
| 128 paths | 2.69 | 4.99 | 1.85× |
| 1,024 paths | 4.41 | 53.63 | 12.16× |
| 4,096 paths | 10.08 | 781.56 | 77.57× |
| 8,192 paths | 17.21 | 3,065.93 | 178.13× |
| Positional, 4,096 paths | 9.62 | 1,196.71 | 124.39× |
| 16 at a time, 4,096 paths | 4.23 | 106.42 | 25.15× |
| Joined, 4,096 paths | 10.89 | 631.38 | 58.00× |

Each shell ran once to warm up and five times in separate runs. At 16,384 paths, JBash took **31.59 ms**. GNU Bash exceeded the 10-second preflight deadline at that size, so the GNU Bash comparison is unmeasured. See the [seven matched comparisons](bench/results/batches.csv) and [batching script](docs/array-batching.md).

### Reporting progress

For each source path, the script prints its position, the total file count and the path. The interpreter now appends words directly to the argument list, avoiding temporary vectors for literals and simple quoted variables on every iteration. JBash reads `${#files[@]}` directly from the array. Three variations count a growing queue, track distinct paths with an associative array or count positional arguments.

| Workload | JBash ms | GNU Bash ms | vs GNU Bash |
| --- | ---: | ---: | ---: |
| 128 paths | 2.86 | 4.47 | 1.56× |
| 1,024 paths | 5.76 | 8.43 | 1.46× |
| 4,096 paths | 15.20 | 20.01 | 1.32× |
| 8,192 paths | 27.59 | 35.93 | 1.30× |
| 12,288 paths | 38.85 | 51.12 | 1.32× |
| Growing queue, 4,096 paths | 17.39 | 22.17 | 1.28× |
| Distinct count, 4,096 paths | 17.84 | 21.37 | 1.20× |
| Argument count, 4,096 paths | 14.74 | 17.71 | 1.20× |

The [eight workloads](bench/results/counts.csv) used one warm-up and 13 interleaved rounds per shell. The runner verified all output bytes before timing. See [how JBash counts paths](docs/array-counts.md).

### Trimming build output

The script reads a build log, removes a diagnostics block with `${report#BEGIN_DIAGNOSTICS*END_DIAGNOSTICS}` and prints the remaining status. JBash [searches the markers in order](vendor/brush-core/src/patterns.rs). The suffix case puts the status first. The two-star case also checks for an intermediate summary marker.

| Workload | JBash ms | GNU Bash ms | vs GNU Bash |
| --- | ---: | ---: | ---: |
| Prefix, 64 rows | 2.44 | 5.76 | 2.37× |
| Prefix, 512 rows | 2.39 | 106.50 | 44.65× |
| Prefix, 1,024 rows | 2.42 | 401.05 | 165.57× |
| Prefix, 2,048 rows | 2.41 | 1,420.45 | 588.76× |
| Suffix, 1,024 rows | 2.50 | 12.91 | 5.18× |
| Two stars, 1,024 rows | 2.42 | 306.41 | 126.42× |

The [six comparisons](bench/results/trim.csv) used one warm-up and five measured runs per shell. In a [separate control run](bench/results/argv-controls.csv), JBash processed 4,096 rows in **2.56 ms**.

### Reading fixed-width records

JBash read an 8 MiB manifest and printed all 16,384 IDs in **44.00 ms**. Each iteration copies the eight requested bytes from a 512-byte ASCII record. The optional check compares the record offset with `${#data}` before each read. JBash counts bytes for scalar lengths. [GNU Bash can count characters instead](docs/compatibility.md) in UTF-8 locales.

| Records | JBash ms | GNU Bash ms | vs GNU Bash |
| --- | ---: | ---: | ---: |
| 128 | 2.91 | 20.28 | 6.96× |
| 1,024 | 4.98 | 981.40 | 196.93× |
| 1,024 with length check | 6.64 | 989.53 | 149.06× |

Each shell ran five times after one warm-up, using the same inputs in separate runs. GNU Bash exceeded the 10-second preflight deadline at 4,096 records. See [the workload design](docs/records.md) and [matched GNU Bash data](bench/results/records-gnu.csv).

### Building reports and searching logs

JBash grows ordinary strings in place for repeated assignments like `report="$report$part"`. In a separate five-run check, building an 8 MiB report took **10.61 ms** with a peak of **39.11 MiB**. GNU Bash’s 4 MiB string test exceeded the 10-second preflight deadline. The table reports matched results through 1 MiB.

| Workload | JBash ms | GNU Bash ms | vs GNU Bash |
| --- | ---: | ---: | ---: |
| Build 128 KiB in a string | 2.47 | 41.38 | 16.73× |
| Build 1 MiB in a string | 3.35 | 2,235.08 | 668.09× |
| Search 4,096 lines with `[[ ]]` | 4.20 | 66.40 | 15.81× |
| Search 32,768 lines with `[[ ]]` | 6.87 | 504.11 | 73.42× |

The array version appends 1 KiB chunks to a single element, then prints the entire report. [JBash reuses the string’s capacity](vendor/brush-core/src/variables.rs). The 8 MiB associative array case used **40.03 MiB** of peak resident memory.

| Array | Output | JBash ms | GNU Bash ms | vs GNU Bash |
| --- | ---: | ---: | ---: | ---: |
| Indexed | 128 KiB | 3.01 | 6.96 | 2.31× |
| Indexed | 1 MiB | 3.87 | 88.39 | 22.87× |
| Indexed | 4 MiB | 7.51 | 1,373.63 | 182.82× |
| Indexed | 8 MiB | 12.20 | 5,431.11 | 445.05× |
| Associative | 128 KiB | 2.63 | 6.69 | 2.55× |
| Associative | 1 MiB | 3.62 | 87.10 | 24.03× |
| Associative | 4 MiB | 6.88 | 1,254.72 | 182.33× |
| Associative | 8 MiB | 11.24 | 5,480.42 | 487.58× |

Both tables compare JBash with GNU Bash 5.3.20 in one session. System Bash 3.2 lacks associative arrays. Each test checks output byte for byte, then performs one warm-up and five timed runs per size.

[Single-session data](bench/results/basics.csv) · [Parallel data](bench/results/parallel.csv) · [Strings and searches](bench/results/scalars.csv) · [Array data](bench/results/assembly.csv)

### How to reproduce

When refreshing results, replace the headline timings, tables and chart together using only the current release and its matched competitors.

The [Rust runner](examples/bench.rs) runs these [workloads](bench/cases.rs) with persistent worker threads. It launches each shell with `posix_spawn` and collects resource usage with `wait4`. Single-session glob and progress tests interleaved JBash, a control build and the listed competitors. For all other rows, we paired fresh JBash results with [competitor measurements](https://github.com/JudeMurphy/JBash/tree/515f664998d0db04f1fed34a8b920cfdd34d3d45/bench/results) from the same day on this M4. We used the same scripts, inputs, sample counts and concurrency. Machine load can vary between runs. The commands below measure all listed shells together.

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
  --shells jbash gnu-bash --sessions 1 --repeats 13 \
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
target/release/examples/bench \
  --shells jbash --sessions 1 --repeats 5 \
  --cases batch-16384 trim-4096 records-16384 concat-8192 >target/large.csv
```

For [paired JBash measurements](bench/results/argv-controls.csv), build [515f664](https://github.com/JudeMurphy/JBash/tree/515f664998d0db04f1fed34a8b920cfdd34d3d45) in a separate checkout with `./scripts/release.sh`. Set `CONTROL` to that checkout’s absolute path to `target/universal/jbash`. In the commands above, use `--compare "$CONTROL" --shells jbash compare` in place of each shell list. Keep the rival names after `compare` only for `counts.csv` and single-session `globs.csv`. To reproduce the combined CSV, collect the `jbash` and `compare` rows from all outputs under one header.

</details>

## Inside JBash

A plain noninteractive `-c` can print a bare literal or a single-quoted string format with `"$@"` without constructing a shell session. Startup hooks, imported functions, redirects, shell options and complex commands still take the interpreter path. If the environment omits the shell or home directory, JBash can read the account record by UID without a second lookup by name.

JBash parses and executes commands itself. GNU Bash serves as a test oracle. The interpreter embeds a patched [Brush core](vendor/brush-core), the [Brush](https://github.com/reubeno/brush) parser and builtins, and a VT terminal editor.

- **Rust SIMD.** The [literal scanner](vendor/brush-core/src/literal.rs) uses NEON on Apple Silicon and checks for SSSE3 on Intel. Short inputs and unsupported CPUs take a scalar path. Use `--features rust-scan` to force scalar scanning.
- **Strings and paths.** [Simple printf formats](src/printf.rs) stream repeated string fields and separators through a bounded buffer after builtin lookup and redirection. The interpreter appends expanded words directly to the argument list, preserving field boundaries and empty arguments in `"$@"`. The [expander](vendor/brush-core/src/expansion.rs) joins ordinary variables inside double quotes, reads positional arguments and trims literal prefixes or suffixes without building a pattern. It can read a scalar’s length or copy only the requested part of an ASCII string. It also counts array elements and selects ranges of positional arguments and indexed arrays directly. Complex arithmetic, Unicode string slices and substitutions use the general expander.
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
