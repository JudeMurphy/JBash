<h1 align="center">
  <img src="docs/images/jbash.webp" width="100%" alt="JBash — Rust shell for macOS by Jude Murphy">
</h1>

<p align="center">
  <a href="#quick-start">Install</a> ·
  <a href="#fuse-read-only-pipelines">Pipelines</a> ·
  <a href="#agent-skill">Agent skill</a> ·
  <a href="#m4-benchmarks">Benchmarks</a>
</p>

**A Rust shell for Intel and Apple Silicon Macs.** [Keep one shell open](#keep-an-agent-shell-open) per coding agent, preserve state across commands, and run supported read-only pipelines in the shell process.

![18.65× vs GNU Bash. 16 files  ·  30 sessions  ·  JBash --fuse. macOS Bash 17.37× for counts and 2.34× for the agent script. GNU Bash 18.65× for counts and 2.81× for the agent script. Zsh 17.68× for counts and 2.34× for the agent script. Dash 16.20× for counts and 1.94× for the agent script. Ksh 17.11× for counts and 2.09× for the agent script. Bars show the count loop. Each ratio divides the shell’s time by JBash time.](docs/images/compare.svg)

With [`--fuse`](#fuse-read-only-pipelines), JBash posted the **lowest median time in [all 16 pipeline tests](#pipeline-fusion-at-1-to-30-sessions)** against five shells. The closest result was 1.02× against Dash. Dash led every [persistent file check](#persistent-agent-throughput).

<details>
<summary><strong>Compare scripts, globbing and repeated searches</strong></summary>

| M4 MacBook Air | JBash median | Relative speed |
| --- | ---: | --- |
| [List 4,096 files with a glob](#listing-files) | **5.26 ms** | 1.25× macOS Bash · 36.87× GNU Bash · 0.58× Dash |
| [Format 4,096 pairs of paths](#batching-paths) | **17.57 ms** | 174.46× GNU Bash |
| [128 literal queries on 32,768 log lines](#single-session) | **8.04 ms** | 89.56× GNU Bash · 24.77× Ksh |
| [Count matches across 16 files, 30 sessions, `--fuse`](#pipeline-fusion-at-1-to-30-sessions) | **15.40 ms** | 17.37× macOS Bash · 18.65× GNU Bash · 16.20× Dash |
| [Run the agent script, 30 sessions, `--fuse`](#pipeline-fusion-at-1-to-30-sessions) | **24.94 ms** | 2.34× macOS Bash · 2.81× GNU Bash · 1.94× Dash |

The opening chart uses [nine shuffled batches](bench/results/fusion.csv) of 30 sessions per shell. Median times include startup. The count loop ran `grep -F 'fn ' "$f" | wc -l` for each of 16 files. The agent script checked a file, searched for a symbol, extracted source, listed a directory and counted lines. Bars show the count loop. Both columns compare each shell’s median with JBash running the same script.

The glob, search and agent tests shuffled the order of the shells each round. The array comparison uses separate runs on the same M4. [See the build details and commands](#how-to-reproduce).

</details>

**Experimental.** Try it alongside Bash. Check [tested features](#what-runs-today) and [known differences](docs/compatibility.md) before relying on it for a script.

## Quick start

The release targets macOS 11 or newer. Install the Xcode Command Line Tools and rustup. [Rust 1.100.0](rust-toolchain.toml) is pinned. Both architectures built and passed signature checks. Runtime tests used an M4 on macOS 26.6.2. Intel, earlier macOS versions and other Apple Silicon chips remain untested.

Keep [JUtils](https://github.com/JudeMurphy/JUtils) beside JBash for Cargo to build the shared `JUtils/reads` library. The resulting executable runs without that checkout.

```sh
git clone https://github.com/JudeMurphy/JUtils.git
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

### Keep an agent shell open

Use `--session` when a trusted runner needs the same directory, functions or variables across several approved requests. At 30 agents, [reusing a shell](#persistent-agent-throughput) handled **11.67×** as many four-file checks per second as launching JBash for each request.

```sh
target/universal/jbash --session --jobs 2 <<'JSON'
{"id":1,"script":"cd src && export FILE=main.rs"}
{"id":2,"script":"test -f \"$FILE\" && echo \"$FILE\""}
{"id":3,"plan":[{"argv":["/bin/test","-f","main.rs"]},{"argv":["/bin/test","-f","cli.rs"]},{"argv":["/usr/bin/head","-n","1","main.rs"],"after":[0,1]}]}
JSON
```

The first two jobs can run together. The third waits for both to succeed. Shell programs always run in order. Send each request and plan step as a JSON object. Positional arrays fail before execution. Check each result for `status`, `blocked_by`, errors and truncated output.

Keep one private worker per task and project. Approve each operation and close the worker when permissions change. Commands have empty stdin. Use standalone execution for job control or complete large streams. See the [session protocol](docs/session.md) for diagnostics, limits and shutdown.

### Fuse read-only pipelines

JBash automatically runs eligible noninteractive macOS reads and pipelines in the shell with captured output. Use `--no-fuse` when a runner requires separate processes for approval, sandboxing or auditing. `--fuse` remains available for compatibility.

```sh
LC_ALL=C target/universal/jbash -c \
  'find src -name "*.rs" | sort | head -20' > target/source-files.txt

target/universal/jbash -o pipefail -c '
  for file in "$@"; do
    grep -F "fn " "$file" | wc -l || exit "$?"
  done
' inspect src/main.rs src/printf.rs > target/function-lines.txt
```

For example, `jbash -c 'grep -nF item data.txt; sed -n 2,5p data.txt; wc -l data.txt'` can read the same file three times without starting a child. The shared JUtils library accepts regular inputs and buffered output up to 8 MiB. Examples include `head -n 2`, `tail -n 3`, `cat`, `cut -b1-20` and `nl -ba`. With byte semantics it also handles `ls -1 DIR`, `cut -c1-20` and `cat FILE | tr a-z A-Z`. A bounded read can feed `wc -l` or a short `head`.

A regular input can feed up to seven filters, for example `cat data | tr -d '\r' | rev | cut -b1-12 | sort | uniq -c` in byte order. With captured output, the shell also handles literal alternatives in `grep -nE 'one|two' data`, repeated fixed patterns, multiple numeric sed ranges, short head and tail counts, multi-file line totals, `ls -t`, `stat -f '%N %z %m'`, numeric `date -u +FORMAT`, `shasum -a 256`, basename, dirname, readlink and realpath. Use sorted, newline-terminated files for `comm -23 a b`. Plain rev, cut, tr, sort and uniq can read inherited regular stdin. Pipes connected from outside the shell and script input are left to the program.

Byte-order operations require C or POSIX semantics. In UTF-8, the shell can also strip ASCII line endings from valid text with `tr` or cut ASCII records. Uncertain cases, including `ls -ld`, unsupported formats, large exported environments, nonblocking or read-only output and finite file-size limits, use the ordinary processes. A bounded pipeline prepares every stage before writing, with no speculative reads from external pipes.

A matching native macOS `jutils` executable can also run reads such as `jutils batch head -n 2 data.txt ::: wc -l data.txt` in the shell. JBash checks for the paired read ABI at the resolved executable on each call. Scripts, older binaries and other builds run normally. No write operation uses this library. Run `JBASH_TEST_JUTILS="$PWD/../JUtils/target/release/jutils" cargo test --release --test fusion` after building both tools to include the cross-repository checks.

The [Rust dispatcher](vendor/brush-core/src/fuse.rs) inspects parsed commands after startup files have run. It can also recognize pipelines in scripts, loops, conditions and command substitutions. It checks the shell’s command cache, PATH, functions and options. For eligible pipelines it reads each input anew, prepares all output and passes each stage’s result to the usual `PIPESTATUS`, `pipefail` and `errexit` handling.

| Pipeline | Limits |
| --- | --- |
| `find DIR -name '*.rs' \| sort`, optionally followed by `head -20` | A literal name or one leading star. Optional `-type f` or `-print`. Physical walk up to 64 levels and 2 MiB of results. Sort accepts up to 65,536 records. |
| `find DIR -name 'Cargo.toml' \| wc -l` | Same walk. Counts line breaks, including those embedded in paths. |
| `grep -F TEXT FILE \| wc -l` or `grep -n TEXT FILE \| head -n 3` | One regular text file up to 8 MiB. Fixed strings or simple literal expressions, with optional line numbers. A miss gives grep status 1. |
| `cat FILE \| wc -l` | One regular file up to 8 MiB. Counts newline bytes, including in binary input. |

Use simple words, quoted literals or a double-quoted scalar such as `"$file"` or `"$1"`. The shell runs ordinary stages for terminals, active traps, tracing, redirections inside the pipeline and unsupported arguments. Large inputs to a truncating `head` stay on real pipes to preserve possible SIGPIPE behavior. [The tests](tests/fusion.rs) use macOS kqueue to check that eligible examples actually avoid child processes.

Line counts work across locales. The find pipeline also allows macOS `C.UTF-8` byte collation. In UTF-8 locales, grep fusion accepts valid UTF-8 text and fixed strings without normalization. `grep -n -F 'café' notes | head -2` works like `grep -nF 'café' notes | head -2`. NUL bytes, invalid UTF-8 in a UTF-8 locale, case folding and other encodings use the original commands. C and POSIX keep byte matching.

For new optimizations, enable the compatible cases automatically. Cover the default and fallback paths in `tests/fusion.rs` and compare their output, statuses and child creation. The benchmark labels `fused` and `jbash` select fusion and `--no-fuse` respectively.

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

The [JBash skill](.agents/skills/jbash/SKILL.md) helps agents choose a runner while preserving project requirements and explicit interpreters.

| Task in this checkout | Route |
| --- | --- |
| Locate one symbol | With [JUtils MCP](https://github.com/JudeMurphy/JUtils/blob/main/docs/worker.md#codex-and-claude-code) enabled, call `jutils_understand` with `{"root":"src","query":"serve"}`. |
| Inspect independent symbols in one scan | Call `jutils_understand` with `{"root":"src","query":["run","serve"]}`. Check each row. Use `jutils_read` to combine symbols and file excerpts. |
| Run an approved script or pipeline | Use `jbash -c` for one command or [a private session](#keep-an-agent-shell-open) to retain state and schedule dependent jobs. |
| Stream background jobs or show a terminal | Use [JTerm](https://github.com/JudeMurphy/JTerm#agent-skill). |

JUtils MCP is read-only. Shell execution needs separate approval. A host already running JBash can opt into [in-process reads](docs/session.md#in-process-jutils-reads) with a trusted `--jcore` library. [Map suggested tests to approved commands](docs/session.md#choose-a-focused-test-with-a-trusted-runner) before running full verification.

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

Both the universal build and the scalar scanner build matched GNU Bash 5.3.20 in **1,298 comparisons each**, with and without `--fuse`. The [Rust test suite](examples/compat.rs) checks stdout, stderr, exit status and filesystem changes across 274 fixed cases and 1,024 generated cases. See the [compatibility matrix](docs/compatibility.md) before relying on JBash for a script.

## M4 benchmarks

The universal JBash binary ran natively on a 10-core M4 MacBook Air with 24 GiB of memory and macOS 26.6.2 (25G83) on December 25, 2026. The competing shells were macOS Bash 3.2.57, GNU Bash 5.3.20, Zsh 5.9, system Dash and Ksh 93u+ 2012-08-01.

Times are medians in milliseconds, including process startup. Each speedup divides the named shell’s time by JBash’s time for the same task. Below 1× means the named shell finished first.

### Persistent agent throughput

![JBash at 100 agents. 11.99× vs fresh JBash. JBash session 25,534 per second, macOS Bash session 25,433 per second, Dash session 58,013 per second, Fresh JBash 2,129 per second.](docs/images/scale.svg)

Each agent checked four project files and printed their basenames 16 times, waiting for each response. The table gives completed requests per second, including shell startup and teardown. Persistent JBash uses JSON frames with separate output, status and diagnostics. Persistent macOS Bash and Dash stream the same script through `-s` with fixed, known output lengths. Dash led at every concurrency level.

| Agents | JBash `--session` | JBash `-c` | Reuse gain | Persistent macOS Bash | Persistent Dash |
|---:|---:|---:|---:|---:|---:|
| 1 | 4,438 | 404 | 10.98× | 5,474 | 11,578 |
| 8 | 21,966 | 2,072 | 10.60× | 21,585 | 44,944 |
| 16 | 21,122 | 2,234 | 9.45× | 23,090 | 52,842 |
| 30 | 26,137 | 2,240 | 11.67× | 25,278 | 59,005 |
| 100 | 25,534 | 2,129 | 11.99× | 25,433 | 58,013 |

At 30 agents, the median first JBash response took 11.03 ms and subsequent p95 was 0.80 ms. For separate one-line reads of `src/main.rs`, JBash with JCore reached 25,343 requests/s. A fresh `jutils-agent` per request reached 3,795/s and a persistent one reached 42,861/s. Prefer the dedicated worker for read-only workloads.

The [100-agent stress test](docs/session.md#stream-integrity-and-memory) checked 2,000 replies and 4,000 external commands under a 64-descriptor limit per shell. A separate 32-job output test used **12.66 MiB** median peak RSS with a byte-identical response, down **66.4%** with bounded serialization.

[Full data with CPU and peak RSS](bench/results/sessions.csv) · [Reproduction and methodology](docs/session.md#verification). These are local command rates on the M4. They exclude model and network latency. The other tables measure separate workloads with fresh processes.

### Pipeline fusion at 1 to 30 sessions

![1 session. First 20 paths 1.02× vs Dash. File counts 6.73× vs Dash. Filter by count 6.90× vs Dash. Agent script 1.20× vs Dash. 8 sessions. First 20 paths 1.51× vs Dash. File counts 11.64× vs Dash. Filter by count 10.87× vs Dash. Agent script 1.63× vs Dash. 16 sessions. First 20 paths 1.37× vs Dash. File counts 14.15× vs Dash. Filter by count 12.93× vs Dash. Agent script 1.87× vs Dash. 30 sessions. First 20 paths 1.63× vs Dash. File counts 16.20× vs Dash. Filter by count 13.99× vs Dash. Agent script 1.94× vs Dash. The closest result was 1.02× against Dash, within possible timing noise.](docs/images/detail.svg)

[Raw timings](bench/results/fusion.csv) · [Task definitions](bench/cases.rs) · [Defaults and limits](#fuse-read-only-pipelines)

The same universal binary ran with and without `--fuse`. Each batch also included the previous JBash binary and all five competing shells. The table reports the fused run. Relative speeds compare median process time at the same concurrency. **Best rival** uses the lowest median among the five other shells. The CPU column is median user plus system time returned by `wait4`. Peak memory is maximum per-process RSS, excluding the rest of the process tree.

<details>
<summary><strong>Inspect all 16 medians, p95 latencies, CPU times and memory measurements</strong></summary>

| Task | Sessions | Median ms | p95 ms | CPU ms | MiB | Scripts/s | vs default | vs macOS Bash | vs best rival |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Find first 20 paths | 1 | 3.38 | 3.80 | 2.14 | 3.94 | 296.0 | 1.48× | 1.44× | Dash 1.02× |
| Count per file | 1 | 3.76 | 4.29 | 2.24 | 4.03 | 266.3 | 6.15× | 7.44× | Dash 6.73× |
| Select by count | 1 | 4.28 | 4.52 | 2.87 | 5.06 | 233.6 | 5.49× | 7.59× | Dash 6.90× |
| Agent script | 1 | 5.05 | 5.79 | 3.46 | 4.34 | 198.2 | 1.46× | 1.58× | Dash 1.20× |
| Find first 20 paths | 8 | 6.54 | 7.11 | 4.42 | 3.97 | 1173.4 | 1.70× | 1.75× | Dash 1.51× |
| Count per file | 8 | 5.69 | 8.10 | 3.72 | 4.06 | 1315.7 | 9.66× | 12.19× | Dash 11.64× |
| Select by count | 8 | 6.69 | 7.36 | 4.91 | 5.11 | 1145.0 | 8.24× | 12.00× | Dash 10.87× |
| Agent script | 8 | 8.09 | 9.26 | 5.89 | 4.38 | 910.5 | 1.72× | 1.97× | Dash 1.63× |
| Find first 20 paths | 16 | 13.24 | 14.17 | 6.21 | 3.98 | 1146.3 | 1.56× | 1.65× | Dash 1.37× |
| Count per file | 16 | 9.30 | 11.81 | 4.00 | 4.06 | 1443.6 | 11.61× | 15.58× | Dash 14.15× |
| Select by count | 16 | 11.83 | 13.19 | 5.26 | 5.11 | 1259.0 | 9.43× | 14.18× | Dash 12.93× |
| Agent script | 16 | 13.60 | 15.03 | 6.36 | 4.38 | 1065.9 | 1.82× | 2.21× | Dash 1.87× |
| Find first 20 paths | 30 | 21.23 | 24.75 | 6.18 | 3.98 | 1252.6 | 1.75× | 1.89× | Dash 1.63× |
| Count per file | 30 | 15.40 | 17.77 | 4.18 | 4.06 | 1673.8 | 13.21× | 17.37× | Dash 16.20× |
| Select by count | 30 | 20.55 | 22.42 | 5.37 | 5.11 | 1349.0 | 10.42× | 15.66× | Dash 13.99× |
| Agent script | 30 | 24.94 | 33.53 | 6.64 | 4.38 | 1072.8 | 1.89× | 2.34× | Dash 1.94× |

</details>

At 30 sessions, the fused count loop completed **1,674 scripts/s**. Dash completed **117/s**. The mixed agent script reached **1,073 scripts/s** in JBash with fusion and **573/s** in Dash. The one-session file listing was close, with only a 2% median latency difference between JBash with fusion and Dash. Across all 16 comparisons, median times for default JBash ranged from 2.1% lower to 3.2% higher than the control. Small differences can reflect scheduling noise.

1. **Find first 20 paths** walks 1,024 files in 16 directories, sorts the 128 Rust paths and prints the first 20.
2. **Count per file** loops over 16 files, each with 128 function lines and 128 comments. Each iteration runs `grep -F 'fn ' "$f" | wc -l`.
3. **Select by count** captures each count with `$(…)`, checks it with `[ ]` and prints matching paths.
4. **Agent script** runs the existing file check, numbered search, excerpt, directory listing and line count. Standalone `sed` and `wc` still launch normally.

<details>
<summary>Reproduce pipeline fusion results</summary>

Build the universal binary here and in a separate checkout of [7840964](https://github.com/JudeMurphy/JBash/tree/78409646cb021a5b5eac8cc8dcf08adb2e9b8150). Set `CONTROL` to that checkout’s absolute `target/universal/jbash` path. Provide GNU Bash 5.3.20 at `target/oracle/bash53`. The runner verifies output, diagnostics and status first. It warms each executable once, then shuffles the eight entries for each batch. The `fused`, `jbash` and `compare` rows refer to the opt-in, default and control runs respectively.

```sh
cargo build --release --locked --example bench
mkdir -p target/fusion
export JBASH=target/universal/jbash
runner=target/release/examples/bench
"$runner" --compare "$CONTROL" --shells fused jbash compare mac-bash gnu-bash zsh dash ksh \
  --sessions 1 --repeats 13 --cases find-head count-loop check-loop agent > target/fusion/one.csv
"$runner" --compare "$CONTROL" --shells fused jbash compare mac-bash gnu-bash zsh dash ksh \
  --sessions 8 16 30 --repeats 9 --cases find-head count-loop check-loop agent > target/fusion/many.csv
{ cat target/fusion/one.csv; tail -n +2 target/fusion/many.csv; } > target/fusion/results.csv
```

</details>

### Single session

The remaining sections show ordinary JBash runs without fusion, measured separately on the same Mac with [the original benchmark build](https://github.com/JudeMurphy/JBash/tree/78409646cb021a5b5eac8cc8dcf08adb2e9b8150). See the [new controls](bench/results/fusion.csv) for the default and opt-in modes measured together.

For 128 searches across 32,768 log lines, JBash took **8.04 ms**. Ksh, the fastest competitor, took **199.11 ms**. Printing one literal took 0.92 ms in Dash and 1.62 ms in JBash. The chart shows all five competitors. The single-session and parallel tables use the fastest competitor for each workload and session count.

![JBash on Apple M4. The mixed file test took 5.24 ms against 6.31 ms for macOS Bash. For 128 searches across 32,768 log lines, the ratios were macOS Bash 69.11×, GNU Bash 89.56×, Zsh 97.99×, Dash 98.13×, Ksh 24.77×. Listing 4,096 visible files with a shell glob took JBash 5.26 ms and GNU Bash 193.89 ms, a 36.87× speedup. At 30 sessions the 16-file count loop took 15.40 ms with --fuse, 17.37× faster than macOS Bash, 18.65× faster than GNU Bash and 16.20× faster than Dash.](docs/images/shells.svg)

<details>
<summary>31 single-session workloads</summary>

| Workload | JBash ms | Fastest rival ms | vs rival |
| --- | ---: | ---: | ---: |
| New home, no-op | 1.68 | Dash 0.97 | 0.58× |
| Warm no-op | 1.65 | Dash 0.94 | 0.57× |
| Print ready | 1.62 | Dash 0.92 | 0.57× |
| 100 loop iterations | 2.74 | Dash 1.14 | 0.42× |
| Syntax check | 2.18 | Dash 1.04 | 0.48× |
| 48 paired expansions | 2.84 | Dash 1.04 | 0.36× |
| 128 literal paths | 2.59 | Dash 0.99 | 0.38× |
| Three-stage pipeline | 4.13 | Dash 2.61 | 0.63× |
| Five external commands | 7.17 | Dash 6.31 | 0.88× |
| Run large script | 3.46 | Dash 1.41 | 0.41× |
| Agent script | 7.03 | Dash 5.90 | 0.84× |
| 32 paths | 3.82 | Dash 2.88 | 0.75× |
| 512 paths | 6.45 | Dash 34.78 | **5.40×** |
| 1,024 paths | 8.70 | Dash 114.29 | **13.14×** |
| 128 log lines | 3.93 | Ksh 3.67 | 0.93× |
| 1,024 log lines | 4.28 | Ksh 9.43 | 2.20× |
| 4,096 log lines | 4.71 | Ksh 28.88 | **6.14×** |
| Print 128 arguments | 1.69 | Dash 0.99 | 0.59× |
| Print 4,096 arguments | 2.04 | Dash 1.84 | 0.90× |
| Print 8,192 arguments | 2.35 | Ksh 2.74 | 1.17× |
| 1,024 calls to printf | 3.67 | Ksh 1.88 | 0.51× |
| Build 128 paths | 2.56 | Dash 1.10 | 0.43× |
| Build 2,048 paths | 5.19 | Ksh 2.09 | 0.40× |
| Format 64 pairs | 1.65 | Dash 0.95 | 0.57× |
| Format 1,024 pairs | 1.79 | Dash 1.25 | 0.70× |
| Format 4,096 pairs | 2.32 | Dash 2.19 | 0.94× |
| Filter 128 paths | 2.61 | Dash 1.10 | 0.42× |
| Filter 2,048 paths | 5.14 | Ksh 2.72 | 0.53× |
| Filter 8,192 paths | 12.49 | Ksh 7.28 | 0.58× |
| 1,024 file tests | 5.48 | Ksh 2.21 | 0.40× |
| 32,768 log lines | 8.04 | Ksh 199.11 | **24.77×** |

</details>

### Checking paths in a loop

Run this in the JBash checkout after building the universal binary. The shell changes directories once for the whole list, then prints `src/main.rs` and `src/printf.rs`. The missing file, empty argument and directory are skipped.

```sh
target/universal/jbash -c '
  root=src
  cd "$root" || exit 1
  for file in "$@"; do
    if test -n "$file" && [ -f "$file" ]; then
      printf "%s/%s\n" "$root" "$file"
    fi
  done
  cd .. && test -f src/main.rs
' inspect main.rs "missing file.rs" "" . printf.rs
```

The [mixed benchmark script](bench/cases.rs) enters `src`, checks 1,024 arguments with `test -n`, applies `[ -f ]` to the 768 nonempty ones, prints 256 matching paths, then returns to the parent directory. The input repeats a regular file, a missing file with a space in its name, an empty argument and a directory.

With 30 concurrent sessions, JBash completed **421.66 scripts/s**, with a per-process p95 of **72.50 ms**. Dash completed **1,007.18 scripts/s**. These results include process startup and exclude terminal rendering.

| One session | JBash ms | vs macOS Bash | vs GNU Bash | Fastest rival ms | vs rival |
| --- | ---: | ---: | ---: | ---: | ---: |
| Run `:` 1,024 times | 3.09 | 1.11× | 1.69× | Ksh 1.35 | 0.44× |
| Echo 1,024 paths with spaces | 3.60 | 1.22× | 1.68× | Ksh 1.52 | 0.42× |
| Call `printf` 1,024 times | 3.67 | 1.25× | 1.74× | Ksh 1.88 | 0.51× |
| Test 1,024 strings with `-n` | 3.27 | 1.41× | 1.78× | Ksh 1.50 | 0.46× |
| Enter `src` and return 128 times | 3.15 | 1.12× | 1.84× | Dash 1.60 | 0.51× |
| Check 1,024 paths with `-f` | 5.48 | 1.10× | 1.40× | Ksh 2.21 | 0.40× |
| Check and print paths in `src` | 5.24 | 1.20× | 1.41× | Ksh 2.14 | 0.41× |
| Expand 2,048 paths | 5.19 | 1.52× | 1.59× | Ksh 2.09 | 0.40× |
| Run five external commands | 7.17 | 1.06× | 1.44× | Dash 6.31 | 0.88× |
| Run the agent script | 7.03 | 1.06× | 1.42× | Dash 5.90 | 0.84× |
| Run `echo ready` | 1.62 | 1.00× | 2.43× | Dash 0.92 | 0.57× |
| Print 128 paths with double quotes | 1.60 | 1.15× | 2.51× | Dash 0.94 | 0.59× |

[All 48 workload and concurrency combinations](docs/agent-loops.md) · [Data for seven executables](bench/results/agent-loops.csv)

### Parallel sessions

Each session runs a fresh process. The [agent script](bench/cases.rs) searches and reads a generated source file, lists Rust paths, sorts them and counts lines. The benchmark measures shell commands without a live agent. See the [per-shell results](bench/results/parallel.csv).

With fusion off, JBash and Dash were within 1% on median latency for the agent script at 30 sessions. See the [fusion measurements](#pipeline-fusion-at-1-to-30-sessions) for the same script with eligible pipelines executed by the shell. Dash completed 614.89 scripts/s and JBash completed 606.35. With 1,024 calls to `printf` per script, JBash handled 920.05 scripts/s, macOS Bash 926.32, GNU Bash 748.30 and Ksh 2,876.70. [Full results](docs/agent-loops.md#completed-scripts-per-second).

The first three numeric columns show median time per JBash process. Each ratio uses the same number of concurrent sessions for both shells.

| Task | 8 sessions (ms) | 16 (ms) | 30 (ms) | vs rival at 8 | 16 | 30 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Warm no-op | 2.46 | 4.28 | 6.83 | 0.64× | 0.64× | 0.64× |
| Print ready | 2.44 | 4.34 | 7.26 | 0.66× | 0.63× | 0.59× |
| Print 128 arguments | 2.45 | 4.17 | 6.98 | 0.67× | 0.67× | 0.65× |
| Print 8,192 arguments | 3.29 | 5.42 | 9.78 | 1.26× | 1.19× | 1.10× |
| Format 1,024 pairs | 2.63 | 4.69 | 8.20 | 0.79× | 0.72× | 0.66× |
| Format 4,096 pairs | 3.20 | 5.14 | 9.50 | 1.01× | 1.01× | 0.92× |
| Agent script | 12.70 | 24.92 | 44.89 | 0.97× | 1.00× | 1.01× |
| Filter 2,048 paths | 10.64 | 18.46 | 33.68 | 0.37× | 0.34× | 0.37× |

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

At 30 sessions, JBash completed **603.54 listings/s** with a **60.83 ms p95** per process. Dash completed **691.08 listings/s**. The [parallel results](bench/results/glob-parallel.csv) include throughput and memory. The table compares median time per process.

| Workload | JBash ms | vs macOS Bash | vs GNU Bash | Fastest rival ms | vs rival |
| --- | ---: | ---: | ---: | ---: | ---: |
| 128 files, `*.rs` | 2.63 | 0.82× | 4.25× | Dash 1.16 | 0.44× |
| 4,096 files, `*.rs` | 4.02 | 1.06× | 47.33× | Dash 2.81 | 0.70× |
| 4,096 files, all | 5.26 | 1.25× | 36.87× | Dash 3.03 | 0.58× |
| 4,096 files, bracket pattern | 4.36 | 0.87× | 39.33× | Dash 2.71 | 0.62× |
| 4,096 files, `*.rs` then `-f` | 7.48 | 1.01× | 23.52× | Ksh 4.26 | 0.57× |
| 64 packages | 3.51 | 0.78× | 9.04× | Dash 1.85 | 0.53× |
| 512 packages | 11.54 | 0.89× | 19.37× | Dash 7.89 | 0.68× |
| 4,096 files, 8 sessions | 14.93 | 2.41× | 50.11× | Dash 11.63 | 0.78× |
| 4,096 files, 16 sessions | 26.14 | 2.38× | 53.45× | Dash 21.78 | 0.83× |
| 4,096 files, 30 sessions | 47.84 | 2.36× | 54.69× | Dash 39.86 | 0.83× |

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
| 128 paths | 2.87 | 4.99 | 1.74× |
| 1,024 paths | 4.57 | 53.63 | 11.75× |
| 4,096 paths | 10.05 | 781.56 | 77.74× |
| 8,192 paths | 17.57 | 3,065.93 | 174.46× |
| Positional, 4,096 paths | 9.74 | 1,196.71 | 122.88× |
| 16 at a time, 4,096 paths | 4.33 | 106.42 | 24.58× |
| Joined, 4,096 paths | 10.62 | 631.38 | 59.44× |

Each shell ran once to warm up and five times in separate runs. At 16,384 paths, JBash took **32.17 ms**. An earlier GNU Bash run exceeded the 10-second preflight deadline at that size, so the GNU Bash comparison is unmeasured. See the [seven matched comparisons](bench/results/batches.csv) and [batching script](docs/array-batching.md).

### Reporting progress

For each source path, the script prints its position, the total file count and the path. The interpreter appends words directly to the argument list, avoiding temporary vectors for literals and simple quoted variables on every iteration. JBash reads `${#files[@]}` directly from the array. Three variations count a growing queue, track distinct paths with an associative array or count positional arguments.

| Workload | JBash ms | GNU Bash ms | vs GNU Bash |
| --- | ---: | ---: | ---: |
| 128 paths | 3.08 | 5.08 | 1.65× |
| 1,024 paths | 5.64 | 8.30 | 1.47× |
| 4,096 paths | 14.87 | 20.03 | 1.35× |
| 8,192 paths | 26.71 | 35.77 | 1.34× |
| 12,288 paths | 37.51 | 50.80 | 1.35× |
| Growing queue, 4,096 paths | 16.62 | 22.21 | 1.34× |
| Distinct count, 4,096 paths | 16.84 | 20.95 | 1.24× |
| Argument count, 4,096 paths | 14.12 | 17.74 | 1.26× |

The [eight workloads](bench/results/counts.csv) used one warm-up and 13 interleaved rounds per shell. The runner verified all output bytes before timing. See [how JBash counts paths](docs/array-counts.md).

### Trimming build output

The script reads a build log, removes a diagnostics block with `${report#BEGIN_DIAGNOSTICS*END_DIAGNOSTICS}` and prints the remaining status. JBash [searches the markers in order](vendor/brush-core/src/patterns.rs). The suffix case puts the status first. The two-star case also checks for an intermediate summary marker.

| Workload | JBash ms | GNU Bash ms | vs GNU Bash |
| --- | ---: | ---: | ---: |
| Prefix, 64 rows | 2.54 | 5.76 | 2.26× |
| Prefix, 512 rows | 2.47 | 106.50 | 43.17× |
| Prefix, 1,024 rows | 2.48 | 401.05 | 161.92× |
| Prefix, 2,048 rows | 2.51 | 1,420.45 | 564.84× |
| Suffix, 1,024 rows | 2.50 | 12.92 | 5.17× |
| Two stars, 1,024 rows | 2.43 | 306.41 | 126.12× |

The [six comparisons](bench/results/trim.csv) used one warm-up and five measured runs per shell. In a [separate control run](bench/results/builtin-controls.csv), JBash processed 4,096 rows in **2.55 ms**.

### Reading fixed-width records

JBash read an 8 MiB manifest and printed all 16,384 IDs in **36.93 ms**. Each iteration copies the eight requested bytes from a 512-byte ASCII record. The optional check compares the record offset with `${#data}` before each read. JBash counts bytes for scalar lengths. [GNU Bash can count characters instead](docs/compatibility.md) in UTF-8 locales.

| Records | JBash ms | GNU Bash ms | vs GNU Bash |
| --- | ---: | ---: | ---: |
| 128 | 2.94 | 20.28 | 6.89× |
| 1,024 | 4.59 | 981.40 | 213.65× |
| 1,024 with length check | 5.95 | 989.53 | 166.36× |

Each shell ran five times after one warm-up, using the same inputs in separate runs. An earlier GNU Bash run exceeded the 10-second preflight deadline at 4,096 records. See [the workload design](docs/records.md) and [matched GNU Bash data](bench/results/records-gnu.csv).

### Building reports and searching logs

JBash grows ordinary strings in place for repeated assignments like `report="$report$part"`. In a separate five-run check, building an 8 MiB report took **10.10 ms** with a peak of **39.16 MiB**. An earlier GNU Bash test with a 4 MiB string exceeded the 10-second preflight deadline. The table reports matched results through 1 MiB.

| Workload | JBash ms | GNU Bash ms | vs GNU Bash |
| --- | ---: | ---: | ---: |
| Build 128 KiB in a string | 2.61 | 41.38 | 15.85× |
| Build 1 MiB in a string | 3.46 | 2,235.08 | 645.14× |
| Search 4,096 lines with `[[ ]]` | 4.07 | 66.40 | 16.31× |
| Search 32,768 lines with `[[ ]]` | 6.64 | 504.11 | 75.92× |

The array version appends 1 KiB chunks to a single element, then prints the entire report. [JBash reuses the string’s capacity](vendor/brush-core/src/variables.rs). The 8 MiB associative array case used **40.06 MiB** of peak resident memory.

| Array | Output | JBash ms | GNU Bash ms | vs GNU Bash |
| --- | ---: | ---: | ---: | ---: |
| Indexed | 128 KiB | 2.84 | 6.96 | 2.45× |
| Indexed | 1 MiB | 3.87 | 88.39 | 22.87× |
| Indexed | 4 MiB | 7.66 | 1,373.63 | 179.34× |
| Indexed | 8 MiB | 12.26 | 5,431.11 | 442.83× |
| Associative | 128 KiB | 2.79 | 6.69 | 2.40× |
| Associative | 1 MiB | 3.48 | 87.10 | 24.99× |
| Associative | 4 MiB | 6.94 | 1,254.72 | 180.84× |
| Associative | 8 MiB | 11.13 | 5,480.42 | 492.43× |

Both tables compare JBash with GNU Bash 5.3.20 in one session. System Bash 3.2 lacks associative arrays. Each test checks output byte for byte, then performs one warm-up and five timed runs per size.

[Single-session data](bench/results/basics.csv) · [Parallel data](bench/results/parallel.csv) · [Strings and searches](bench/results/scalars.csv) · [Array data](bench/results/assembly.csv)

### How to reproduce

When refreshing results, replace the headline timings, tables and chart together using only the current release and its matched competitors.

The [Rust runner](examples/bench.rs) launches each shell with `posix_spawn` and collects resource usage with `wait4`. The twelve [script and loop tests](bench/results/agent-loops.csv) used all five competitors in shuffled order at 1, 8, 16 and 30 sessions. At one session we also interleaved competitors for all 31 [basic workloads](bench/results/basics.csv), the all-files glob and the GNU Bash progress comparisons.

The other comparisons pair fresh JBash results with [competitor measurements](https://github.com/JudeMurphy/JBash/tree/28d480eede5c09a4e5e41b3b747917680d16ace0/bench/results) taken separately on this M4 with the same inputs, sample counts and concurrency. Machine load can vary between runs. [Two-build controls](bench/results/builtin-controls.csv) ran alongside the current universal build on every workload. The commands below measure all listed shells together.

The runner checks output, diagnostics and exit status before timing and shuffles shell order each round with OS caches enabled. The portable benchmarks use one warm-up and 13 measured batches at one session or nine at higher concurrency. Fresh-home runs use five new home directories without a warm-up. CSVs include p95 latency, CPU time and peak RSS. A separate [CPU utilization run](bench/results/resources.csv) covers 18 scripts across all six shells at each session count. The runner sums the wall time of nine batches and divides total child CPU seconds by that time to report average busy cores. For the mixed agent script, JBash used 0.91, 6.57, 7.44 and 7.75 cores on average at 1, 8, 16 and 30 sessions. These figures reflect the usage returned by `wait4` for the shell processes. They exclude the benchmark driver, time between batches and any descendant CPU time the OS did not charge to the shell.

Each shell gets the same scripts and fixtures. The agent script checks, searches and reads source, enumerates paths, sorts and counts lines. The single-quoted argument tests call `printf '%s\n' "$@"` once. The loop calls it once per path. The build tests expand `"$root/$p.$ext"` inside a loop. Pair formatting uses `printf '%s:%s\n' "$@"` with two arguments per record. The filters use `case` to select Rust and Python source paths, then print each match. File tests check 1,024 existing and missing paths. Log searches make 128 literal queries per file with 64 hits and 64 misses. Timed output goes to `/dev/null`, so these numbers exclude terminal rendering.

<details>
<summary>Run the benchmarks</summary>

Build the universal release above and provide a trusted GNU Bash 5.3.20 at `target/oracle/bash53`.

```sh
cargo build --locked --release --example bench
export JBASH=target/universal/jbash
target/release/examples/bench --resources \
  --shells jbash mac-bash gnu-bash zsh dash ksh --sessions 1 8 16 30 --repeats 9 \
  --cases warm parse expand builtins literals pipeline echo-ready print-double \
    noop-loop echo-loop print-loop test-loop cd-loop file-tests walk-loop paths-2048 \
    external agent >target/resources.csv
target/release/examples/bench \
  --shells jbash mac-bash gnu-bash zsh dash ksh --sessions 1 --repeats 13 \
  --cases echo-ready print-double noop-loop echo-loop print-loop test-loop cd-loop \
  file-tests walk-loop paths-2048 external agent >target/loops.csv
target/release/examples/bench \
  --shells jbash mac-bash gnu-bash zsh dash ksh --sessions 8 16 30 --repeats 9 \
  --cases echo-ready print-double noop-loop echo-loop print-loop test-loop cd-loop \
  file-tests walk-loop paths-2048 external agent >target/loops-p.csv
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

See the [benchmark notes](docs/agent-loops.md#reproduce-the-paired-comparison) for the interleaved control run and the exact combination of shells and cases behind each CSV.

</details>

## Inside JBash

For a plain noninteractive `-c`, JBash can run `echo ready`, `printf ready` and [simple quoted formats](src/printf.rs) such as `printf "%s\n" "$@"` without constructing a shell session. Single and double quotes work when the format contains no active substitutions or shell escapes. Startup hooks, imported functions, redirects, shell options and complex commands still take the interpreter path. If the environment omits the shell or home directory, JBash can read the account record by UID without a second lookup by name.

JBash parses and executes commands itself. GNU Bash serves as a test oracle. The interpreter embeds a patched [Brush core](vendor/brush-core), the [Brush](https://github.com/reubeno/brush) parser and builtins, and a VT terminal editor.

- **Rust SIMD.** The [literal scanner](vendor/brush-core/src/literal.rs) uses NEON on Apple Silicon and checks for SSSE3 on Intel. Short inputs and unsupported CPUs take a scalar path. Use `--features rust-scan` to force scalar scanning.
- **Strings and paths.** [Simple printf formats](src/printf.rs) stream repeated string fields and separators through a bounded buffer after builtin lookup and redirection. The interpreter appends expanded words directly to the argument list, preserving field boundaries and empty arguments in `"$@"`. The [expander](vendor/brush-core/src/expansion.rs) joins ordinary variables inside double quotes, reads positional arguments and trims literal prefixes or suffixes without building a pattern. It can read a scalar’s length or copy only the requested part of an ASCII string. It also counts array elements and selects ranges of positional arguments and indexed arrays directly. Complex arithmetic, Unicode string slices and substitutions use the general expander.
- **Faster decisions.** The [interpreter](vendor/brush-core/src/interp.rs) can inspect a string in `case` or `[[ ]]` without copying it. Simple patterns such as `src/*.rs` match directly. Compound patterns, case folding and fallthrough use the general matcher. [File tests](src/condition.rs) check the filesystem after builtin resolution, without reusing old results.
- **Fewer process launches.** [Simple builtins](src/main.rs) such as `echo` and `cd` run after normal command resolution. A plain `cd` updates the working directory, `PWD` and `OLDPWD` through the same shell routines. Flags, `CDPATH` and physical directory mode use the full builtin. A single pipeline stage no longer needs a heap queue. Eligible external commands use macOS `posix_spawnp`. Commands that need descriptor remapping or foreground terminal control follow the general execution path.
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
target/release/examples/compat --fuse --bash "$GNU_BASH" --fuzz 1024

# Check the same cases with the portable scanner.
cargo test --locked --release --features rust-scan --test native
cargo build --locked --release --features rust-scan
JBASH=target/release/jbash target/release/examples/compat --bash "$GNU_BASH" --fuzz 1024
JBASH=target/release/jbash target/release/examples/compat --fuse --bash "$GNU_BASH" --fuzz 1024
cargo build --locked --release
```

---

<p align="center">
  <a href="https://github.com/JudeMurphy">Jude Murphy</a> &nbsp; / &nbsp;
  <a href="https://github.com/JudeMurphy/JTerm">JTerm</a> ·
  <strong>JBash</strong> ·
  <a href="https://github.com/JudeMurphy/JUtils">JUtils</a>
</p>
