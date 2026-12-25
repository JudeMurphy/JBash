# JBash

**A Rust shell for Apple Silicon and Intel Macs. One universal executable, no Rosetta required.**

JBash runs Bash-style scripts, interactive terminals and parallel coding-agent sessions. It parses and executes commands itself. GNU Bash serves as a test oracle.

On an M4 MacBook Air, JBash processed **1,024 paths in 10.85 ms** and searched **4,096 log lines in 5.39 ms**. That’s **10.59×** and **5.39×** as fast as the fastest competing shell. Dash won warm startup and the single-session agent script. [Compare all 26 workloads](#m4-benchmarks).

**Experimental.** Try it alongside Bash. [Known differences](docs/compatibility.md) include job control, startup files, some builtins and expansion edge cases.

[Quick start](#quick-start) · [Agent skill](#agent-skill) · [Tested features](#what-runs-today) · [M4 benchmarks](#m4-benchmarks) · [Installation](#optional-user-installation) · [JTerm](#use-jbash-in-jterm) · [Verify](#verify)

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

Both the universal build and the scalar scanner build matched GNU Bash 5.3.20 in **1,168 comparisons each**. The [test suite](tests/compat.py) checks stdout, stderr, exit status and filesystem changes across 144 fixed cases and 1,024 generated cases. See the [compatibility matrix](docs/compatibility.md) before relying on JBash for a script.

## M4 benchmarks

**Formatting 4,096 pairs of strings improved from 153.55 to 1,281.43 jobs per second at 30 sessions.** That’s 8.35× the throughput of [fe5aca5](https://github.com/JudeMurphy/JBash/commit/fe5aca5). Dash still led with 1,924 jobs per second. At the same concurrency, the mixed agent script reached 482.71 jobs per second, 2% behind the previous build and 5% ahead of Dash.

### Single session

Building 2,048 paths from quoted variables took 6.32 ms, down from 8.88 ms. The largest pair-formatting test improved 1.89×. Results for the 21 existing cases ranged from 0.97× to 1.02× the previous speed. Three workloads beat every competitor by at least 3×.

The ratios divide the previous or fastest rival’s median time by JBash time. Below 1× means slower. Small differences can vary between runs.

| Workload | JBash ms | Previous ms | vs previous | Fastest rival ms | vs rival |
| --- | ---: | ---: | ---: | ---: | ---: |
| New home, no-op | 1.67 | 1.67 | 1.00× | Dash 1.00 | 0.60× |
| Warm no-op | 1.68 | 1.64 | 0.98× | Dash 0.96 | 0.57× |
| Print ready | 2.58 | 2.58 | 1.00× | Dash 0.97 | 0.37× |
| 100 loop iterations | 3.01 | 3.05 | 1.01× | Dash 1.17 | 0.39× |
| Syntax check | 2.23 | 2.20 | 0.99× | Dash 1.03 | 0.46× |
| 48 paired expansions | 2.67 | 2.68 | 1.00× | Dash 1.05 | 0.39× |
| 128 literal paths | 2.79 | 2.72 | 0.98× | Dash 1.07 | 0.38× |
| Three-stage pipeline | 3.99 | 4.02 | 1.01× | Dash 2.63 | 0.66× |
| Five external commands | 7.52 | 7.41 | 0.99× | Dash 6.68 | 0.89× |
| Run large script | 3.54 | 3.60 | 1.02× | Dash 1.43 | 0.40× |
| Agent script | 7.25 | 7.22 | 1.00× | Dash 6.15 | 0.85× |
| 32 paths | 4.11 | 4.14 | 1.01× | Dash 2.97 | 0.72× |
| 512 paths | 7.03 | 7.00 | 1.00× | Dash 34.94 | **4.97×** |
| 1,024 paths | 10.85 | 10.59 | 0.98× | Dash 114.87 | **10.59×** |
| 128 log lines | 4.25 | 4.29 | 1.01× | Ksh 3.82 | 0.90× |
| 1,024 log lines | 4.72 | 4.64 | 0.98× | Ksh 9.59 | 2.03× |
| 4,096 log lines | 5.39 | 5.34 | 0.99× | Ksh 29.05 | **5.39×** |
| Print 128 arguments | 2.57 | 2.55 | 0.99× | Dash 1.00 | 0.39× |
| Print 4,096 arguments | 3.27 | 3.34 | 1.02× | Dash 1.96 | 0.60× |
| Print 8,192 arguments | 4.04 | 3.92 | 0.97× | Dash 2.95 | 0.73× |
| 1,024 calls to printf | 4.61 | 4.63 | 1.00× | Ksh 1.97 | 0.43× |
| Build 128 paths | 2.79 | 2.93 | 1.05× | Dash 1.13 | 0.41× |
| Build 2,048 paths | 6.32 | 8.88 | 1.41× | Ksh 2.09 | 0.33× |
| Format 64 pairs | 2.53 | 2.57 | 1.02× | Dash 0.99 | 0.39× |
| Format 1,024 pairs | 2.83 | 3.67 | 1.30× | Dash 1.32 | 0.47× |
| Format 4,096 pairs | 3.84 | 7.26 | 1.89× | Dash 2.37 | 0.62× |

### Parallel sessions

The first three columns compare median jobs per second with the previous JBash build. The last three compare with the fastest competing shell at the same width. Single-field printing at eight sessions fell 6% in the 4,096-argument case. The largest gains came from formatting multiple fields per record.

| Workload | 8 vs previous | 16 | 30 | 8 vs rival | 16 | 30 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Warm no-op | 0.97× | 0.96× | 0.98× | 0.63× | 0.62× | 0.58× |
| Print ready | 0.97× | 0.98× | 1.01× | 0.41× | 0.42× | 0.44× |
| 128 literal paths | 0.97× | 1.01× | 1.02× | 0.45× | 0.43× | 0.42× |
| 48 paired expansions | 1.05× | 0.96× | 1.02× | 0.45× | 0.44× | 0.43× |
| Print 128 arguments | 1.04× | 0.95× | 0.98× | 0.42× | 0.42× | 0.44× |
| Print 4,096 arguments | 0.94× | 1.02× | 0.98× | 0.63× | 0.68× | 0.61× |
| Print 8,192 arguments | 1.02× | 0.96× | 1.00× | 0.81× | 0.82× | 0.79× |
| 1,024 calls to printf | 0.99× | 0.99× | 0.98× | 0.25× | 0.23× | 0.24× |
| Agent script | 1.02× | 0.98× | 0.98× | 1.02× | 1.02× | 1.05× |
| Build 128 paths | 1.06× | 1.03× | 1.00× | 0.44× | 0.43× | 0.42× |
| Build 2,048 paths | 1.26× | 1.15× | 1.05× | 0.27× | 0.24× | 0.23× |
| Format 64 pairs | 1.03× | 1.03× | 1.04× | 0.43× | 0.47× | 0.45× |
| Format 1,024 pairs | 2.82× | **3.07×** | **3.15×** | 0.51× | 0.52× | 0.51× |
| Format 4,096 pairs | **8.09×** | **8.18×** | **8.35×** | 0.71× | 0.69× | 0.67× |

[Single-session measurements](bench/results/fields-single.csv) · [Parallel measurements](bench/results/fields-parallel.csv) · [Earlier results at fe5aca5](https://github.com/JudeMurphy/JBash/blob/fe5aca5/README.md#m4-benchmarks) · [Scanner timings](bench/results/universal-scan.txt)

### How to reproduce

The [runner](bench/run.py) checks output, diagnostics and status before timing. It shuffles the shell order each round with OS caches enabled. Each warm test has one warm-up and 13 measured batches at one session or nine at higher concurrency. Fresh-home runs use five new home directories without a warm-up. CSVs include p95 latency, CPU time and peak RSS.

Each shell gets the same scripts and fixtures. The agent script checks, searches and reads source, enumerates paths, sorts and counts lines. The three argument tests call `printf '%s\n' "$@"` once. The loop calls it once per path. The build tests expand `"$root/$p.$ext"` inside a loop. Pair formatting uses `printf '%s:%s\n' "$@"` with two arguments per record. Timed output goes to `/dev/null`, so these numbers exclude terminal rendering.

Tested December 24, 2026 on an Apple M4, 10 cores, 24 GiB, macOS 26.6.2 (25G83). Both JBash builds ran their ARM64 slice. Competitors were macOS Bash 3.2.57, GNU Bash 5.3.20, Zsh 5.9, system Dash and Ksh 93u+ 2012-08-01.

<details>
<summary>Run the paired benchmarks</summary>

Build the universal release above and provide a trusted GNU Bash 5.3.20 at `target/oracle/bash53`.

```sh
old=$(mktemp -d "$PWD/target/previous.XXXXXX")
git archive fe5aca5 | tar -xf - -C "$old"
(cd "$old" && ./scripts/release.sh)
export JBASH=target/universal/jbash
python3 bench/run.py --compare "$old/target/universal/jbash" \
  --shells jbash mac-bash gnu-bash zsh dash ksh compare --sessions 1 --repeats 13 \
  --cases fresh-home warm warm-print builtins parse expand literals pipeline external large \
  agent names-small names names-large log-small log-medium log print-128 print-4096 print-8192 print-loop \
  paths-128 paths-2048 pairs-128 pairs-2048 pairs-8192 >target/single.csv
python3 bench/run.py --compare "$old/target/universal/jbash" \
  --shells jbash mac-bash gnu-bash zsh dash ksh compare --sessions 8 16 30 --repeats 9 \
  --cases warm warm-print literals expand print-128 print-4096 print-8192 print-loop \
  agent paths-128 paths-2048 pairs-128 pairs-2048 pairs-8192 >target/parallel.csv
```

</details>

## Inside JBash

The interpreter embeds a patched [Brush core](vendor/brush-core), the [Brush](https://github.com/reubeno/brush) parser and builtins, and a VT terminal editor.

- **Rust SIMD.** The [literal scanner](vendor/brush-core/src/literal.rs) uses NEON on Apple Silicon and checks for SSSE3 on Intel. Short inputs and unsupported CPUs take a scalar path. Use `--features rust-scan` to force scalar scanning.
- **Strings and paths.** [Simple printf formats](src/printf.rs) stream repeated string fields and separators through a bounded buffer after builtin lookup and redirection. A whole quoted `"$@"` preserves the original argument boundaries directly. The [expander](vendor/brush-core/src/expansion.rs) joins ordinary variables inside double quotes, reads positional arguments and trims literal prefixes or suffixes without building a pattern. Complex quoting, arrays, dynamic variables and side effects use the general expander.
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

Build the universal binary first. Set `GNU_BASH` to a trusted, current GNU Bash 5.3 executable. The Python harnesses default to `target/oracle/bash53` when `--bash` is omitted. The tests use temporary directories inside `target`, controlled environments and synthetic inputs. Run them without elevated privileges.

```sh
cargo fmt --check
cargo clippy --locked --release --all-targets -- -D warnings
cargo test --locked --release
export JBASH=target/universal/jbash
/usr/bin/python3 tests/compat.py --bash "$GNU_BASH" --fuzz 1024
/usr/bin/python3 tests/system.py
```

See the [previous benchmark notes](docs/performance.md) and [project history](docs/handoff.md) for the original M4 build.
