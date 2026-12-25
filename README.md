<h1 align="center">
  <img src="docs/images/jbash.webp" width="100%" alt="JBash — Rust shell for macOS by Jude Murphy">
</h1>

<p align="center">
  <a href="#quick-start">Get started</a> ·
  <a href="#agent-skill">Agent skill</a> ·
  <a href="#m4-benchmarks">Benchmarks</a> ·
  <a href="#verify">Verify</a>
</p>

**JBash is a Rust shell for Intel and Apple Silicon Macs.** Run Bash-style scripts, use JBash interactively in [JTerm](#use-jbash-in-jterm) or give each coding agent its own shell session.

On an M4 MacBook Air, JBash printed 8,192 paths in **2.30 ms**, **1.14×** the speed of Dash, the closest competitor. In a [string-building stress test](#building-reports-and-searching-logs), it assembled a 1 MiB report in 1 KiB chunks **482× as fast as GNU Bash**. [Compare six shells](#single-session) or [browse all 43 matched workloads](#m4-benchmarks).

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

The [JBash skill](.agents/skills/jbash/SKILL.md) guides agents through scripts, loops, pipelines and exit codes on Intel and Apple Silicon Macs. It preserves explicit interpreters and project requirements. Use [JUtils](https://github.com/JudeMurphy/JUtils#git-and-agents) to read specific files and [JTerm](https://github.com/JudeMurphy/JTerm#agent-skill) for a visible session.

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

Both the universal build and the scalar scanner build matched GNU Bash 5.3.20 in **1,231 comparisons each**. The [Rust test suite](examples/compat.rs) checks stdout, stderr, exit status and filesystem changes across 207 fixed cases and 1,024 generated cases. See the [compatibility matrix](docs/compatibility.md) before relying on JBash for a script.

## M4 benchmarks

The universal JBash binary ran natively on a 10-core M4 MacBook Air with 24 GiB of memory and macOS 26.6.2 (25G83) on December 25, 2026. The competing shells were macOS Bash 3.2.57, GNU Bash 5.3.20, Zsh 5.9, system Dash and Ksh 93u+ 2012-08-01.

Times are medians in milliseconds, including process startup. Each speedup divides the named shell’s time by JBash’s time for the same task. Below 1× means the named shell finished first.

### Single session

![JBash speedups against five shells on Apple M4. Searching 32,768 log lines took macOS Bash 68.58×, GNU Bash 88.36×, Zsh 98.15×, Dash 98.02× and Ksh 24.64× as long as JBash.](docs/images/shells.svg)

For 128 searches across 32,768 log lines, JBash took **8.03 ms**. Ksh, the fastest competitor, took **197.95 ms**. Dash led on a single literal at 0.89 ms to JBash’s 1.60 ms. The chart shows all five competitors. The single-session and parallel tables use the fastest competitor for each workload and session count.

<details>
<summary>All 31 single-session workloads</summary>

| Workload | JBash ms | Fastest rival ms | vs rival |
| --- | ---: | ---: | ---: |
| New home, no-op | 1.69 | Dash 0.97 | 0.58× |
| Warm no-op | 1.57 | Dash 0.92 | 0.59× |
| Print ready | 1.60 | Dash 0.89 | 0.56× |
| 100 loop iterations | 3.00 | Dash 1.08 | 0.36× |
| Syntax check | 2.14 | Dash 0.97 | 0.45× |
| 48 paired expansions | 2.57 | Dash 0.94 | 0.37× |
| 128 literal paths | 2.52 | Dash 0.96 | 0.38× |
| Three-stage pipeline | 4.07 | Dash 2.48 | 0.61× |
| Five external commands | 7.22 | Dash 6.11 | 0.85× |
| Run large script | 3.52 | Ksh 1.41 | 0.40× |
| Agent script | 7.03 | Dash 5.79 | 0.82× |
| 32 paths | 4.13 | Dash 2.77 | 0.67× |
| 512 paths | 7.01 | Dash 34.89 | **4.97×** |
| 1,024 paths | 10.89 | Dash 114.43 | **10.51×** |
| 128 log lines | 3.77 | Ksh 3.52 | 0.93× |
| 1,024 log lines | 4.18 | Ksh 9.32 | 2.23× |
| 4,096 log lines | 5.00 | Ksh 28.53 | **5.71×** |
| Print 128 arguments | 1.58 | Dash 0.90 | 0.57× |
| Print 4,096 arguments | 1.97 | Dash 1.78 | 0.90× |
| Print 8,192 arguments | 2.30 | Dash 2.62 | 1.14× |
| 1,024 calls to printf | 4.17 | Ksh 1.79 | 0.43× |
| Build 128 paths | 2.55 | Dash 1.03 | 0.40× |
| Build 2,048 paths | 6.16 | Ksh 2.03 | 0.33× |
| Format 64 pairs | 1.58 | Dash 0.90 | 0.57× |
| Format 1,024 pairs | 1.74 | Dash 1.20 | 0.69× |
| Format 4,096 pairs | 2.29 | Dash 2.09 | 0.91× |
| Filter 128 paths | 2.55 | Dash 1.03 | 0.40× |
| Filter 2,048 paths | 5.93 | Ksh 2.63 | 0.44× |
| Filter 8,192 paths | 16.30 | Ksh 7.24 | 0.44× |
| 1,024 file tests | 6.11 | Ksh 1.93 | 0.32× |
| 32,768 log lines | 8.03 | Ksh 197.95 | **24.64×** |

</details>

### Parallel sessions

Each session runs a fresh process. The first three numeric columns show median time per JBash process. Each ratio uses the same number of concurrent sessions for both shells.

| Task | 8 sessions (ms) | 16 (ms) | 30 (ms) | vs rival at 8 | 16 | 30 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Warm no-op | 2.63 | 4.36 | 7.47 | 0.60× | 0.63× | 0.59× |
| Print ready | 2.59 | 4.48 | 7.45 | 0.62× | 0.61× | 0.57× |
| Print 128 arguments | 2.59 | 4.24 | 7.85 | 0.63× | 0.66× | 0.58× |
| Print 8,192 arguments | 3.85 | 5.63 | 10.33 | 1.07× | 1.14× | 1.04× |
| Format 1,024 pairs | 2.88 | 4.77 | 8.23 | 0.72× | 0.71× | 0.65× |
| Format 4,096 pairs | 3.52 | 5.34 | 9.43 | 0.92× | 0.97× | 0.92× |
| Agent script | 12.57 | 24.13 | 43.66 | 0.95× | 0.99× | 1.01× |
| Filter 2,048 paths | 19.93 | 36.04 | 66.57 | 0.20× | 0.17× | 0.19× |

### Building reports and searching logs

JBash grows ordinary strings in place for repeated assignments like `report="$report$part"`. Building an 8 MiB report from 8,192 chunks took **11.57 ms** with a peak of **39.27 MiB** in a [separate seven-run test](docs/string-growth.md). GNU Bash’s 4 MiB string test exceeded the 10-second preflight deadline while the runner waited for output and exit. The table reports matched results through 1 MiB.

| Workload | JBash ms | GNU Bash ms | vs GNU Bash |
| --- | ---: | ---: | ---: |
| Build 128 KiB in a string | 3.65 | 41.38 | 11.35× |
| Build 1 MiB in a string | 4.64 | 2,235.08 | 482.00× |
| Search 4,096 lines with `[[ ]]` | 4.62 | 66.40 | 14.36× |
| Search 32,768 lines with `[[ ]]` | 7.95 | 504.11 | 63.42× |

The array version appends 1 KiB chunks to a single element, then prints the entire report. [JBash reuses the string’s capacity](vendor/brush-core/src/variables.rs). The 8 MiB associative array case used **40.19 MiB** of peak resident memory.

| Array | Output | JBash ms | GNU Bash ms | vs GNU Bash |
| --- | ---: | ---: | ---: | ---: |
| Indexed | 128 KiB | 2.81 | 6.96 | 2.48× |
| Indexed | 1 MiB | 4.49 | 88.39 | 19.69× |
| Indexed | 4 MiB | 8.90 | 1,373.63 | 154.41× |
| Indexed | 8 MiB | 13.82 | 5,431.11 | 393.11× |
| Associative | 128 KiB | 2.88 | 6.69 | 2.32× |
| Associative | 1 MiB | 4.28 | 87.10 | 20.37× |
| Associative | 4 MiB | 8.11 | 1,254.72 | 154.80× |
| Associative | 8 MiB | 12.26 | 5,480.42 | 447.00× |

Both tables compare JBash with GNU Bash 5.3.20 in one session. System Bash 3.2 lacks associative arrays. Each test checks output byte for byte, then performs one warm-up and five timed runs per size.

[Single-session data](bench/results/basics.csv) · [Parallel data](bench/results/parallel.csv) · [Strings and searches](bench/results/scalars.csv) · [Array data](bench/results/assembly.csv)

### How to reproduce

When refreshing results, replace the headline timings, tables and chart together using only the current release and its matched competitors.

The [Rust runner](examples/bench.rs) runs these [workloads](bench/cases.rs) with persistent worker threads. It launches each shell with `posix_spawn` and collects resource usage with `wait4`. Driver overhead can affect timings, so measure all shells together.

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
```

</details>

## Inside JBash

A plain noninteractive `-c` can print a bare literal or a single-quoted string format with `"$@"` without constructing a shell session. Startup hooks, imported functions, redirects, shell options and complex commands still take the interpreter path. If the environment omits the shell or home directory, JBash can read the account record by UID without a second lookup by name.

JBash parses and executes commands itself. GNU Bash serves as a test oracle. The interpreter embeds a patched [Brush core](vendor/brush-core), the [Brush](https://github.com/reubeno/brush) parser and builtins, and a VT terminal editor.

- **Rust SIMD.** The [literal scanner](vendor/brush-core/src/literal.rs) uses NEON on Apple Silicon and checks for SSSE3 on Intel. Short inputs and unsupported CPUs take a scalar path. Use `--features rust-scan` to force scalar scanning.
- **Strings and paths.** [Simple printf formats](src/printf.rs) stream repeated string fields and separators through a bounded buffer after builtin lookup and redirection. A whole quoted `"$@"` preserves the original argument boundaries directly. The [expander](vendor/brush-core/src/expansion.rs) joins ordinary variables inside double quotes, reads positional arguments and trims literal prefixes or suffixes without building a pattern. Complex quoting, arrays, dynamic variables and side effects use the general expander.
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
