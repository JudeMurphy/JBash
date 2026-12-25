# JBash

**A Rust shell for Apple Silicon and Intel Macs. One universal executable, no Rosetta required.**

JBash runs Bash-style scripts, interactive terminals and parallel coding-agent sessions. It parses and executes commands itself. GNU Bash serves as a test oracle.

On an M4 MacBook Air, JBash processed **1,024 paths in 11.47 ms** and searched **4,096 log lines in 6.23 ms**. That was **10.20×** and **5.05×** as fast as the fastest competing shell in each test. Dash won the warm startup and mixed agent tests. [See all 17 workloads](#m4-benchmarks).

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

Both the universal build and the scalar scanner build matched GNU Bash 5.3.20 in **1,151 comparisons each**. The [test suite](tests/compat.py) checks stdout, stderr, exit status and filesystem changes across 127 fixed cases and 1,024 generated cases. See the [compatibility matrix](docs/compatibility.md) before relying on JBash for a script.

## M4 benchmarks

**Three of 17 one-session workloads beat every competitor by at least 3×.** The new path expansion cut 1,024-path latency from 17.07 ms to 11.47 ms. Warm no-op latency grew from 1.64 ms to 1.81 ms with the portable build. For short jobs, shell startup and child process launches dominate.

The first four numeric columns compare median wall times in milliseconds, the change from [78b9f11](https://github.com/JudeMurphy/JBash/commit/78b9f11) and the fastest competing time. The last four columns compare JBash with the **fastest of five other shells at each width**. At one session the ratio is competitor time divided by JBash time. At higher counts it is JBash sessions per second divided by the best competing rate. Below 1× means slower. Bold marks the 3× target.

| Workload | JBash ms | Previous ms | vs previous | Best rival ms | 1 | 8 | 16 | 30 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| New home, no-op | 1.90 | 1.74 | 0.91× | Dash 1.12 | 0.59× | 0.57× | 0.60× | 0.63× |
| Warm no-op | 1.81 | 1.64 | 0.90× | Dash 1.00 | 0.55× | 0.56× | 0.59× | 0.60× |
| Print ready | 2.85 | 2.85 | 1.00× | Dash 1.04 | 0.36× | 0.41× | 0.45× | 0.40× |
| 100 loop iterations | 3.21 | 3.08 | 0.96× | Dash 1.23 | 0.38× | 0.42× | 0.42× | 0.40× |
| Syntax check | 2.42 | 2.25 | 0.93× | Dash 1.06 | 0.44× | 0.44× | 0.49× | 0.47× |
| 48 paired expansions | 2.89 | 2.83 | 0.98× | Dash 1.10 | 0.38× | 0.44× | 0.43× | 0.42× |
| 128 literal paths | 2.87 | 2.67 | 0.93× | Dash 1.04 | 0.36× | 0.41× | 0.42× | 0.41× |
| Three-stage pipeline | 4.08 | 3.78 | 0.93× | Dash 2.62 | 0.64× | 0.81× | 0.85× | 0.86× |
| Five external commands | 7.89 | 7.38 | 0.94× | Dash 6.67 | 0.85× | 0.93× | 0.94× | 0.97× |
| Run large script | 4.01 | 3.92 | 0.98× | Dash 1.50 | 0.37× | 0.41× | 0.42× | 0.40× |
| Agent script | 7.50 | 7.42 | 0.99× | Dash 6.25 | 0.83× | 0.95× | 0.97× | 1.00× |
| 32 paths | 4.17 | 4.30 | 1.03× | Dash 2.96 | 0.71× | 0.75× | 0.76× | 0.75× |
| 512 paths | 7.83 | 10.43 | 1.33× | Dash 35.69 | **4.56×** | **4.50×** | **4.25×** | **4.22×** |
| 1,024 paths | 11.47 | 17.07 | 1.49× | Dash 116.99 | **10.20×** | **9.20×** | **8.63×** | **8.88×** |
| 128 log lines | 4.46 | 4.40 | 0.99× | Ksh 4.00 | 0.90× | 0.89× | 0.92× | 0.95× |
| 1,024 log lines | 4.72 | 4.68 | 0.99× | Ksh 10.03 | 2.13× | 1.95× | 1.75× | 2.01× |
| 4,096 log lines | 6.23 | 6.26 | 1.00× | Ksh 31.46 | **5.05×** | **4.85×** | **4.66×** | **5.02×** |

[All 476 results, including p95, CPU and RSS](bench/results/universal.csv) · [Scanner timings](bench/results/universal-scan.txt) · [Previous M4 results](docs/performance.md)

The [runner](bench/run.py) checks stdout and status on fixed inputs, then interleaves nine timed batches per shell and width after a warm-up. The fresh-home case uses five batches with empty home directories. OS caches stay enabled. The agent script checks a file, searches and reads source, enumerates paths, sorts and counts lines. The path and log tests run the same shell scripts across implementations. Timed output goes to /dev/null.

Tested December 24, 2026 on an Apple M4, 10 cores, 24 GiB, macOS 26.6.2 (25G83). Competitors were macOS Bash 3.2.57, GNU Bash 5.3.20, Zsh 5.9, the system Dash and Ksh 93u+ 2012-08-01. The older binary was tuned for M4. The new one ran its ARM64 slice.

<details>
<summary>Reproduce on the benchmark Mac</summary>

Build the universal release above and provide a trusted GNU Bash 5.3.20 at `target/oracle/bash53`. The previous release needs an M4. On other hardware omit the previous build, the `--compare` option and the final `compare` shell.

```sh
old=$(mktemp -d "$PWD/target/baseline.XXXXXX")
git archive 78b9f11 | tar -xf - -C "$old"
(cd "$old" && cargo build --locked --release)
JBASH=target/universal/jbash python3 bench/run.py --compare "$old/target/release/jbash" \
  --shells jbash mac-bash gnu-bash zsh dash ksh compare --repeats 9 --cold 5 \
  --cases fresh-home warm warm-print builtins parse expand literals pipeline external large \
  agent names-small names names-large log-small log-medium log > target/results.csv
rustc --edition 2024 -C opt-level=3 bench/scan.rs -o target/scanner
target/scanner
```

</details>

## Inside JBash

The interpreter embeds a patched [Brush core](vendor/brush-core), the [Brush](https://github.com/reubeno/brush) parser and builtins, and a VT terminal editor.

- **Rust SIMD.** The [literal scanner](vendor/brush-core/src/literal.rs) uses NEON on Apple Silicon and checks for SSSE3 on Intel. Short inputs and unsupported CPUs take a scalar path. Use `--features rust-scan` to force scalar scanning.
- **Quoted strings and paths.** The [expander](vendor/brush-core/src/expansion.rs) reads simple string values directly and trims literal prefixes or suffixes without building a pattern. Complex quoting, arrays, dynamic variables and side effects use the general expander.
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
