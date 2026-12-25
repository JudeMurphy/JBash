# JBash

**A Rust shell for Apple Silicon and Intel Macs. One universal executable, no Rosetta required.**

JBash runs Bash-style scripts, interactive terminals and parallel coding-agent sessions. It parses and executes commands itself. GNU Bash serves as a test oracle.

On an M4 MacBook Air, JBash processed **1,024 paths in 10.31 ms** and searched **4,096 log lines in 5.20 ms**. Those runs were **11.11×** and **5.60×** as fast as the next fastest shell. Dash won the warm startup and single-session agent tests. [Compare all 21 workloads](#m4-benchmarks).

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

Both the universal build and the scalar scanner build matched GNU Bash 5.3.20 in **1,158 comparisons each**. The [test suite](tests/compat.py) checks stdout, stderr, exit status and filesystem changes across 134 fixed cases and 1,024 generated cases. See the [compatibility matrix](docs/compatibility.md) before relying on JBash for a script.

## M4 benchmarks

**Thirty sessions printing 8,192 paths each went from 78.72 to 1,557.51 jobs/s**, a 19.79× gain over [3fa8762](https://github.com/JudeMurphy/JBash/commit/3fa8762). Ksh still led at 1,936.50 jobs/s. The mixed agent script improved 1.08× at 30 sessions. The universal executable shrank from 21.71 MB to 14.17 MB.

### Single session

All 17 original workloads improved by 1.02× to 1.11× in this run. Printing one large argument list gained up to 2.81×. Three workloads cleared 3× against every competing shell. The ratios divide the previous or rival median time by JBash time. Below 1× means slower. Small differences can vary between runs.

| Workload | JBash ms | Previous ms | vs previous | Fastest rival ms | vs rival |
| --- | ---: | ---: | ---: | ---: | ---: |
| New home, no-op | 1.62 | 1.78 | 1.10× | Dash 1.00 | 0.62× |
| Warm no-op | 1.60 | 1.72 | 1.08× | Dash 0.93 | 0.58× |
| Print ready | 2.39 | 2.53 | 1.06× | Dash 0.93 | 0.39× |
| 100 loop iterations | 2.97 | 3.12 | 1.05× | Dash 1.14 | 0.39× |
| Syntax check | 2.16 | 2.35 | 1.09× | Dash 1.03 | 0.48× |
| 48 paired expansions | 2.71 | 2.83 | 1.04× | Dash 1.05 | 0.39× |
| 128 literal paths | 2.37 | 2.55 | 1.08× | Dash 0.97 | 0.41× |
| Three-stage pipeline | 3.51 | 3.75 | 1.07× | Dash 2.44 | 0.69× |
| Five external commands | 6.81 | 7.05 | 1.03× | Dash 6.05 | 0.89× |
| Run large script | 3.48 | 3.60 | 1.04× | Dash 1.38 | 0.40× |
| Agent script | 6.82 | 6.97 | 1.02× | Dash 5.75 | 0.84× |
| 32 paths | 3.97 | 4.17 | 1.05× | Dash 2.90 | 0.73× |
| 512 paths | 6.58 | 7.31 | 1.11× | Dash 34.69 | **5.27×** |
| 1,024 paths | 10.31 | 11.24 | 1.09× | Dash 114.58 | **11.11×** |
| 128 log lines | 3.87 | 4.24 | 1.10× | Ksh 3.59 | 0.93× |
| 1,024 log lines | 4.28 | 4.60 | 1.07× | Ksh 9.42 | 2.20× |
| 4,096 log lines | 5.20 | 5.39 | 1.04× | Ksh 29.11 | **5.60×** |
| Print 128 arguments | 2.37 | 2.58 | 1.09× | Dash 0.95 | 0.40× |
| Print 4,096 arguments | 2.95 | 6.55 | 2.23× | Dash 1.88 | 0.64× |
| Print 8,192 arguments | 3.76 | 10.57 | 2.81× | Dash 2.86 | 0.76× |
| 1,024 calls to printf | 4.59 | 5.28 | 1.15× | Ksh 1.99 | 0.43× |

### Parallel sessions

Each ratio compares median jobs per second at the same concurrency. The first three columns use the previous JBash build. The last three use the fastest competitor at each width. Paired expansions at eight sessions and the print loop at 30 regressed.

| Workload | 8 vs previous | 16 | 30 | 8 vs rival | 16 | 30 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Warm no-op | 1.11× | 1.15× | 1.10× | 0.67× | 0.64× | 0.61× |
| Print ready | 1.07× | 1.03× | 1.08× | 0.46× | 0.44× | 0.45× |
| 128 literal paths | 1.05× | 1.10× | 1.08× | 0.43× | 0.45× | 0.45× |
| 48 paired expansions | 0.93× | 1.12× | 1.07× | 0.39× | 0.45× | 0.44× |
| Print 128 arguments | 1.21× | 1.24× | 1.24× | 0.46× | 0.48× | 0.45× |
| Print 4,096 arguments | **10.27×** | **11.99×** | **12.49×** | 0.68× | 0.69× | 0.66× |
| Print 8,192 arguments | **16.03×** | **18.84×** | **19.79×** | 0.81× | 0.78× | 0.80× |
| 1,024 calls to printf | 1.02× | 1.04× | 0.98× | 0.22× | 0.20× | 0.18× |
| Agent script | 1.02× | 1.03× | 1.08× | 0.99× | 1.03× | 1.02× |

[Single-session measurements](bench/results/arguments.csv) · [Parallel measurements](bench/results/arguments-parallel.csv) · [Earlier 17-workload run at 3fa8762](bench/results/universal.csv) · [Scanner timings](bench/results/universal-scan.txt)

### How to reproduce

The [runner](bench/run.py) checks output, diagnostics and status before timing. It shuffles the shell order each round with OS caches enabled. Each warm test has one warm-up and 13 measured batches at one session or nine at higher concurrency. Fresh-home runs use five new home directories without a warm-up. CSVs include p95 latency, CPU time and peak RSS.

Each shell gets the same scripts and fixtures. The agent script checks, searches and reads source, enumerates paths, sorts and counts lines. The three argument tests call `printf '%s\n' "$@"` once. The loop calls it once per path. Timed output goes to `/dev/null`, so these numbers exclude terminal rendering.

Tested December 24, 2026 on an Apple M4, 10 cores, 24 GiB, macOS 26.6.2 (25G83). Both JBash builds ran their ARM64 slice. Competitors were macOS Bash 3.2.57, GNU Bash 5.3.20, Zsh 5.9, system Dash and Ksh 93u+ 2012-08-01.

<details>
<summary>Run the paired benchmarks</summary>

Build the universal release above and provide a trusted GNU Bash 5.3.20 at `target/oracle/bash53`.

```sh
old=$(mktemp -d "$PWD/target/previous.XXXXXX")
git archive 3fa8762 | tar -xf - -C "$old"
(cd "$old" && ./scripts/release.sh)
export JBASH=target/universal/jbash
python3 bench/run.py --compare "$old/target/universal/jbash" \
  --shells jbash mac-bash gnu-bash zsh dash ksh compare --sessions 1 --repeats 13 \
  --cases fresh-home warm warm-print builtins parse expand literals pipeline external large \
  agent names-small names names-large log-small log-medium log print-128 print-4096 print-8192 print-loop >target/current.csv
python3 bench/run.py --compare "$old/target/universal/jbash" \
  --shells jbash mac-bash gnu-bash zsh dash ksh compare --sessions 8 16 30 --repeats 9 \
  --cases warm warm-print literals expand print-128 print-4096 print-8192 print-loop agent >target/parallel.csv
```

</details>

## Inside JBash

The interpreter embeds a patched [Brush core](vendor/brush-core), the [Brush](https://github.com/reubeno/brush) parser and builtins, and a VT terminal editor.

- **Rust SIMD.** The [literal scanner](vendor/brush-core/src/literal.rs) uses NEON on Apple Silicon and checks for SSSE3 on Intel. Short inputs and unsupported CPUs take a scalar path. Use `--features rust-scan` to force scalar scanning.
- **Strings and paths.** [Simple printf formats](src/printf.rs) stream strings through a bounded buffer after builtin lookup and redirection. A whole quoted `"$@"` preserves the original argument boundaries directly. The [expander](vendor/brush-core/src/expansion.rs) reads simple string values directly and trims literal prefixes or suffixes without building a pattern. Complex quoting, arrays, dynamic variables and side effects use the general expander.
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
