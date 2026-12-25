# JBash

**A native ARM64 shell for Apple M4 Macs, built with Rust and hand-tuned AArch64 assembly.**

JBash brings familiar Bash syntax to interactive terminals, scripts and parallel sessions for coding agents like Claude Code and Codex. It parses and executes commands itself, using GNU Bash as a reference in tests.

On a 10-core M4, JBash extracted 1,024 filenames **6.57× faster than Dash** and searched a 4,096-line build log **4.73× faster than Ksh**. Those were the fastest competing shells in each [benchmark](#processing-paths-and-searching-build-logs). With 30 sessions running [a mix of coding-agent commands](#coding-agent-throughput), JBash and Dash finished within 1% of each other.

**Experimental.** Try it alongside Bash. [Known differences](docs/compatibility.md) include job control, startup files, some builtins and expansion edge cases.

[Quick start](#quick-start) · [Agent skill](#agent-skill) · [Tested features](#what-runs-today) · [M4 benchmarks](#m4-benchmarks) · [Installation](#optional-user-installation) · [JTerm](#use-jbash-in-jterm) · [Verify](#verify)

## Quick start

Use an M4 Mac with Xcode Command Line Tools and Rust. The tested build used Rust 1.100.0 on macOS 26.6.2. Run Cargo from the repository root so it picks up [`target-cpu=apple-m4`](.cargo/config.toml). Older CPUs may lack required instructions.

```sh
git clone https://github.com/JudeMurphy/JBash.git
cd JBash
cargo build --release --locked
file target/release/jbash
target/release/jbash --version
```

Extract filenames from an array, then pass a command through standard input.

```sh
target/release/jbash -c 'files=(src/main.rs src/cli.rs); printf "%s\n" "${files[@]##*/}"'
# main.rs
# cli.rs

printf '%s\n' 'echo "$1"' | target/release/jbash -s -- hello
# hello
```

Run a trusted script with `target/release/jbash path/to/script.sh arg1 arg2`. Use `-n` to check syntax without executing the script. Invoking a script directly still uses the interpreter named in its shebang.

### Try an interactive session

Start with an isolated home directory and a minimal environment. Type `exit` to leave. Your default shell stays unchanged.

```sh
mkdir -p -m 700 target/demo
env -i HOME="$PWD/target/demo" PATH=/usr/bin:/bin TERM=xterm-256color \
  "$PWD/target/release/jbash" --noprofile --norc -i
```

JBash normally inherits its environment. Noninteractive startup can run `BASH_ENV`. Interactive shells may read `~/.bashrc` and login shells may read `/etc/profile` and a user profile. History defaults to `~/.jbash_history`. A startup file can override that setting.

## Agent skill

The [JBash skill](.agents/skills/jbash/SKILL.md) tells coding agents to prefer JBash for compatible local commands on Apple silicon Macs. It preserves explicit interpreters and falls back to the usual shell when JBash is unavailable.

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

Run this command with Python 3 and Codex’s built-in skill installer.

```sh
python3 "${CODEX_HOME:-$HOME/.codex}/skills/.system/skill-installer/scripts/install-skill-from-github.py" --repo JudeMurphy/JBash --path .agents/skills/jbash
```

The installer stops if the skill already exists.

## What runs today

| Use | Tested features |
| --- | --- |
| Interactive terminal | Line editing, history, Tab completion, aliases, Ctrl-C, Ctrl-Z and `fg` |
| Bash scripts | Functions, indexed and associative arrays, loops, arithmetic, `[[ … ]]`, globbing and parameter expansion |
| Automation | Pipelines, `pipefail`, redirection, heredocs, command and process substitution, traps and PID waits |

Both the M4 build and the Rust-only scanner build matched GNU Bash 5.3.20 in **1,145 comparisons each**. The [test suite](tests/compat.py) checks stdout, stderr, exit status and filesystem changes across 121 fixed cases and 1,024 generated cases. See the [compatibility matrix](docs/compatibility.md) before relying on JBash for a script.

## M4 benchmarks

The [benchmark runner](bench/run.py) checks output and exit status before timing identical scripts on six shells. Results below are medians over 21 rounds on a 10-core M4 running macOS 26.6.2. The [standard suite](bench/results/m4-standard.csv) covers 88,935 timed launches, including a previous JBash build as a control.

### Processing paths and searching build logs

The path script splits a list at newlines and prints each filename with `"${entry##*/}"`. The log script uses `case` to look up 128 test names and prints the 64 matches. JBash can search for a literal delimiter or a quoted string directly in both scripts.

Single-session elapsed time in milliseconds, including startup. **Lower is better.**

| Input | JBash | macOS Bash 3.2 | GNU Bash 5.3 | Zsh 5.9 | Dash | Ksh 93u+ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 32 paths | 4.19 | 4.31 | 6.74 | 4.29 | **2.90** | 3.06 |
| 512 paths | **10.39** | 59.04 | 70.77 | 99.81 | 35.48 | 53.78 |
| 1,024 paths | **17.58** | 213.49 | 253.61 | 375.15 | 115.54 | 202.76 |
| 128 log lines | 4.65 | 6.32 | 9.34 | 7.02 | 5.50 | **3.84** |
| 1,024 log lines | **4.89** | 21.17 | 28.37 | 28.92 | 26.82 | 9.68 |
| 4,096 log lines | **6.18** | 72.80 | 93.27 | 102.16 | 100.10 | 29.25 |

JBash beat the fastest alternative by at least **2× on three of the six inputs**. Dash won the shortest path list and Ksh won the smallest log. Compared with [the previous JBash build](docs/performance.md#single-session-results), the largest path and log cases improved by 2.11× and 5.13× respectively.

### Concurrent throughput

At 30 sessions, JBash processed **474 path lists per second** to Dash’s 138 and searched **919 logs per second** to Ksh’s 190. Each multiplier compares JBash throughput with the fastest competing shell at that session count.

| Workload | Fastest alternative | 8 sessions | 16 sessions | 30 sessions |
| --- | --- | ---: | ---: | ---: |
| Extract 512 filenames | Dash | 3.32× | 3.29× | **3.43×** |
| Search 4,096 log lines | Ksh | 4.78× | 4.95× | **4.85×** |

[Throughput in scripts per second](docs/performance.md#concurrent-throughput) · [Path and log measurements](bench/results/m4-lists.csv) · [Input sizes](bench/results/m4-sizes.csv)

### Coding-agent throughput

**At 30 concurrent sessions, JBash completed 552 command sequences per second.** That’s 22% more than Zsh, 20% more than macOS Bash and 43% more than GNU Bash. Dash completed 548. The gap between JBash and Dash was under 1% at both 16 and 30 sessions.

Each shell searched source code, printed selected lines, sorted file paths and counted lines in the same synthetic project. The table shows completed sequences per second across all sessions. Higher is better.

| Sessions | JBash | macOS Bash 3.2 | GNU Bash 5.3 | Zsh 5.9 | Dash | Ksh 93u+ |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 137.06 | 128.98 | 96.75 | 128.72 | **166.87** | 154.47 |
| 8 | 576.29 | 484.58 | 406.45 | 492.29 | **589.39** | 546.34 |
| 16 | **578.70** | 487.30 | 403.24 | 488.91 | 577.22 | 533.67 |
| 30 | **551.94** | 458.21 | 385.60 | 453.03 | 548.49 | 512.29 |

In a [61-round repeat at 30 sessions](docs/performance.md#standard-suite-rerun), Dash finished slightly ahead at 497 sequences per second to JBash’s 492. The two runs show no consistent winner.

### Single-session latency

Dash led all 11 standard workloads in a single session. JBash fell short of the [2× target](docs/performance.md#six-shell-performance-target) on all 11 at every session count. The table shows six of those workloads in milliseconds, including startup. **Lower is better.**

| Workload | JBash | macOS Bash 3.2 | GNU Bash 5.3 | Zsh 5.9 | Dash | Ksh 93u+ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Run `printf ready` | 2.52 | 1.70 | 4.01 | 1.92 | **0.91** | 1.16 |
| Parse a 514-line script | 2.18 | 2.22 | 4.64 | 2.58 | **1.02** | 1.27 |
| Execute the same script | 3.85 | 3.06 | 5.46 | 2.79 | **1.45** | 1.50 |
| Run a three-stage pipeline | 3.76 | 3.65 | 6.27 | 3.91 | **2.50** | 2.81 |
| Launch five external commands | 7.08 | 7.82 | 10.42 | 7.81 | **6.36** | 6.74 |
| Complete one agent sequence | 7.30 | 7.75 | 10.34 | 7.77 | **5.99** | 6.47 |

[Reproduce the benchmarks](docs/performance.md#workloads-and-reproduction) · [Full results, p95 latency, CPU time and peak memory](docs/performance.md)

<details>
<summary>Earlier JBash build · File and text processing vs. macOS Bash and GNU Bash</summary>

**From 1.64 seconds to 4.38 milliseconds.** This one line reads a data URI from a file and prints everything after the last comma. With a 64 KiB Base64 payload, [JBash at `25bce0b`](https://github.com/JudeMurphy/JBash/tree/25bce0b1567189d394ed949382d59bef608da3e2) ran it **374× faster than macOS Bash** and **382× faster than GNU Bash 5.3**.

```bash
uri=$(<"$1"); printf '%s\n' "${uri##*,}"
```

JBash reads the file directly and searches backward for the comma once. Earlier versions of JBash tested progressively shorter prefixes against a regular expression. The same optimization handles everyday expressions like `"${path##*/}"`, which extracts a filename from a path.

| Workload | JBash | macOS Bash 3.2 | GNU Bash 5.3 |
| --- | ---: | ---: | ---: |
| Extract a 64 KiB payload | **4.38 ms** | 1,635.30 ms | 1,673.49 ms |
| Rewrite 320 paths in a test report | **3.17 ms** | 952.82 ms | 5.22 ms |
| Read and print a 1.38 MB file | **3.99 ms** | 28.87 ms | 26.86 ms |
| Extract a 1 KiB payload | 2.89 ms | **2.76 ms** | 4.83 ms |

[Raw measurements for the previous build](bench/results/expansion.csv)

</details>

## Inside JBash

The interpreter embeds a patched [Brush core](vendor/brush-core), the [Brush](https://github.com/reubeno/brush) parser and builtins, and a VT terminal editor.

- **32 bytes at a time.** A hand-written [AArch64 NEON scanner](vendor/brush-core/src/literal.rs) identifies plain ASCII words that can skip field splitting and pathname expansion. Short inputs use Rust. Build with `--features rust-scan` to compare the Rust implementation.
- **Faster string matching.** [Pattern matching](vendor/brush-core/src/patterns.rs) uses direct string operations for simple prefixes, suffixes and substring searches. Complex patterns and case-insensitive matches use the general matcher.
- **Fewer process launches.** Builtins run inside the shell. Eligible external commands use macOS `posix_spawnp`. Commands that need descriptor remapping or foreground terminal control follow the general execution path.
- **Behavior checked against Bash.** The [test harness](tests/compat.py) gives both shells identical synthetic inputs in separate directories. [Native tests](tests/native.rs) exercise 10,000 parser inputs and compare the two scanners byte by byte. [Terminal tests](tests/system.py) exercise job control, cancellation and descriptor cleanup.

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

Build the release binary first. Set `GNU_BASH` to a trusted, current GNU Bash 5.3 executable. The Python harnesses default to `target/oracle/bash53` when `--bash` is omitted. The tests use temporary directories inside `target`, controlled environments and synthetic inputs. Run them without elevated privileges.

```sh
cargo fmt --check
cargo clippy --locked --release --all-targets -- -D warnings
cargo test --locked --release
/usr/bin/python3 tests/compat.py --bash "$GNU_BASH" --fuzz 1024
/usr/bin/python3 tests/system.py
```

See [performance](docs/performance.md) for the benchmark procedure and [handoff](docs/handoff.md) for source provenance, the tested milestone and priorities.
