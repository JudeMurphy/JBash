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

On an M4 MacBook Air, JBash ran **128 searches across 32,768 log lines in 7.68 ms**. That’s **25.78×** as fast as Ksh, the quickest rival on this test, and **1.30×** the previous JBash speed. [Compare all 31 workloads](#m4-benchmarks).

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

Both the universal build and the scalar scanner build matched GNU Bash 5.3.20 in **1,180 comparisons each**. The [test suite](tests/compat.py) checks stdout, stderr, exit status and filesystem changes across 156 fixed cases and 1,024 generated cases. See the [compatibility matrix](docs/compatibility.md) before relying on JBash for a script.

## M4 benchmarks

![Single-session path filtering on an M4. Compared with 508890d, JBash ran 1.37× as fast with 128 paths, 3.14× with 2,048 paths and 4.12× with 8,192 paths.](docs/images/paths.svg)

**Filtering 8,192 source paths took 16.80 ms, down from 69.15 ms.** Ksh won this task and Dash led on startup. JBash now matches simple `case` patterns such as `src/*.rs` without compiling a regular expression. It also searches ordinary quoted variables in place. [508890d](https://github.com/JudeMurphy/JBash/commit/508890d) is the baseline throughout.

### Single session

Two path filters improved by more than 3× over the previous build. Four workloads ran at least 3× as fast as the fastest rival. The agent script improved 1%, warm startup was flat and the 1,024-path basename script took 3% longer.

The ratios divide the previous or fastest rival’s median time by JBash time. Below 1× means slower. Small differences can vary between runs.

| Workload | JBash ms | Previous ms | vs previous | Fastest rival ms | vs rival |
| --- | ---: | ---: | ---: | ---: | ---: |
| New home, no-op | 1.65 | 1.67 | 1.01× | Dash 1.04 | 0.63× |
| Warm no-op | 1.55 | 1.55 | 1.00× | Dash 0.89 | 0.57× |
| Print ready | 2.45 | 2.46 | 1.00× | Dash 0.94 | 0.38× |
| 100 loop iterations | 3.25 | 3.17 | 0.98× | Dash 1.37 | 0.42× |
| Syntax check | 2.15 | 2.17 | 1.01× | Dash 1.00 | 0.47× |
| 48 paired expansions | 2.52 | 2.49 | 0.99× | Dash 1.00 | 0.40× |
| 128 literal paths | 2.54 | 2.57 | 1.01× | Dash 1.03 | 0.41× |
| Three-stage pipeline | 3.73 | 3.78 | 1.02× | Dash 2.57 | 0.69× |
| Five external commands | 6.85 | 6.93 | 1.01× | Dash 6.16 | 0.90× |
| Run large script | 3.38 | 3.43 | 1.01× | Dash 1.45 | 0.43× |
| Agent script | 6.83 | 6.88 | 1.01× | Dash 5.83 | 0.85× |
| 32 paths | 3.77 | 3.74 | 0.99× | Dash 2.88 | 0.76× |
| 512 paths | 6.81 | 6.91 | 1.02× | Dash 35.47 | **5.21×** |
| 1,024 paths | 10.91 | 10.59 | 0.97× | Dash 117.41 | **10.76×** |
| 128 log lines | 3.92 | 4.14 | 1.06× | Ksh 3.83 | 0.98× |
| 1,024 log lines | 4.11 | 4.35 | 1.06× | Ksh 9.38 | 2.28× |
| 4,096 log lines | 4.69 | 5.10 | 1.09× | Ksh 29.69 | **6.33×** |
| Print 128 arguments | 2.35 | 2.32 | 0.99× | Dash 0.95 | 0.40× |
| Print 4,096 arguments | 3.08 | 3.15 | 1.02× | Dash 1.98 | 0.64× |
| Print 8,192 arguments | 4.03 | 3.97 | 0.99× | Dash 2.98 | 0.74× |
| 1,024 calls to printf | 4.33 | 4.34 | 1.00× | Ksh 1.90 | 0.44× |
| Build 128 paths | 2.61 | 2.64 | 1.01× | Dash 1.07 | 0.41× |
| Build 2,048 paths | 6.01 | 5.97 | 0.99× | Ksh 2.04 | 0.34× |
| Format 64 pairs | 2.39 | 2.40 | 1.00× | Dash 1.00 | 0.42× |
| Format 1,024 pairs | 2.70 | 2.75 | 1.02× | Dash 1.32 | 0.49× |
| Format 4,096 pairs | 3.71 | 3.70 | 1.00× | Dash 2.41 | 0.65× |
| Filter 128 paths | 2.68 | 3.67 | 1.37× | Dash 1.15 | 0.43× |
| Filter 2,048 paths | 6.01 | 18.84 | **3.14×** | Ksh 2.85 | 0.47× |
| Filter 8,192 paths | 16.80 | 69.15 | **4.12×** | Ksh 7.61 | 0.45× |
| 1,024 file tests | 6.51 | 6.69 | 1.03× | Ksh 2.09 | 0.32× |
| 32,768 log lines | 7.68 | 10.02 | 1.30× | Ksh 197.91 | **25.78×** |

### Parallel sessions

At 30 sessions, JBash filtered 104.81 lists of 8,192 paths per second (1.50× the previous rate). The mixed agent script reached 574.93 jobs per second, compared with 578.62 for the previous build and 578.88 for Dash. The first three columns compare median jobs per second with the previous JBash. The last three compare with the fastest rival at each session count.

| Workload | 8 vs previous | 16 | 30 | 8 vs rival | 16 | 30 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Warm no-op | 1.02× | 0.99× | 0.99× | 0.65× | 0.60× | 0.59× |
| Print ready | 1.04× | 0.98× | 0.99× | 0.46× | 0.45× | 0.42× |
| 128 literal paths | 0.99× | 1.02× | 0.98× | 0.46× | 0.46× | 0.44× |
| 48 paired expansions | 0.98× | 0.95× | 1.02× | 0.45× | 0.44× | 0.42× |
| Print 128 arguments | 0.99× | 1.02× | 0.99× | 0.44× | 0.46× | 0.45× |
| Print 4,096 arguments | 1.02× | 0.95× | 1.00× | 0.69× | 0.68× | 0.66× |
| Print 8,192 arguments | 1.00× | 1.00× | 0.98× | 0.80× | 0.83× | 0.81× |
| 1,024 calls to printf | 0.98× | 1.00× | 1.01× | 0.22× | 0.20× | 0.20× |
| Agent script | 1.00× | 0.98× | 0.99× | 0.98× | 0.99× | 0.99× |
| Build 128 paths | 1.01× | 1.02× | 1.03× | 0.47× | 0.47× | 0.47× |
| Build 2,048 paths | 1.02× | 0.99× | 1.01× | 0.24× | 0.21× | 0.21× |
| Format 64 pairs | 1.06× | 1.04× | 0.98× | 0.48× | 0.46× | 0.42× |
| Format 1,024 pairs | 1.00× | 1.01× | 1.02× | 0.53× | 0.51× | 0.51× |
| Format 4,096 pairs | 0.92× | 0.97× | 0.95× | 0.65× | 0.68× | 0.68× |
| Filter 128 paths | 1.30× | 1.37× | 1.41× | 0.45× | 0.43× | 0.42× |
| Filter 2,048 paths | 1.65× | 1.63× | 1.54× | 0.25× | 0.25× | 0.22× |
| Filter 8,192 paths | 1.76× | 1.57× | 1.50× | 0.19× | 0.18× | 0.15× |
| 1,024 file tests | 1.01× | 1.02× | 1.03× | 0.42× | 0.43× | 0.41× |

[Single-session measurements](bench/results/case-single.csv) · [Parallel measurements](bench/results/case-parallel.csv) · [Earlier results at 508890d](https://github.com/JudeMurphy/JBash/blob/508890d/README.md#m4-benchmarks) · [Scanner timings](bench/results/universal-scan.txt)

### How to reproduce

The [runner](bench/run.py) checks output, diagnostics and status before timing. It shuffles the shell order each round with OS caches enabled. Each warm test has one warm-up and 13 measured batches at one session or nine at higher concurrency. Fresh-home runs use five new home directories without a warm-up. CSVs include p95 latency, CPU time and peak RSS.

Each shell gets the same scripts and fixtures. The agent script checks, searches and reads source, enumerates paths, sorts and counts lines. The three argument tests call `printf '%s\n' "$@"` once. The loop calls it once per path. The build tests expand `"$root/$p.$ext"` inside a loop. Pair formatting uses `printf '%s:%s\n' "$@"` with two arguments per record. The filters use `case` to select Rust and Python source paths, then print each match. File tests check 1,024 existing and missing paths. Log searches make 128 literal queries per file with 64 hits and 64 misses. Timed output goes to `/dev/null`, so these numbers exclude terminal rendering.

Tested December 25, 2026 on an Apple M4, 10 cores, 24 GiB, macOS 26.6.2 (25G83). Both JBash builds ran their ARM64 slice. Competitors were macOS Bash 3.2.57, GNU Bash 5.3.20, Zsh 5.9, system Dash and Ksh 93u+ 2012-08-01.

<details>
<summary>Run the paired benchmarks</summary>

Build the universal release above and provide a trusted GNU Bash 5.3.20 at `target/oracle/bash53`.

```sh
old=$(mktemp -d "$PWD/target/previous.XXXXXX")
git archive 508890d | tar -xf - -C "$old"
(cd "$old" && ./scripts/release.sh)
export JBASH=target/universal/jbash
python3 bench/run.py --compare "$old/target/universal/jbash" \
  --shells jbash mac-bash gnu-bash zsh dash ksh compare --sessions 1 --repeats 13 \
  --cases fresh-home warm warm-print builtins parse expand literals pipeline external large \
  agent names-small names names-large log-small log-medium log print-128 print-4096 print-8192 print-loop \
  paths-128 paths-2048 pairs-128 pairs-2048 pairs-8192 \
  case-128 case-2048 case-8192 file-tests log-large >target/single.csv
python3 bench/run.py --compare "$old/target/universal/jbash" \
  --shells jbash mac-bash gnu-bash zsh dash ksh compare --sessions 8 16 30 --repeats 9 \
  --cases warm warm-print literals expand print-128 print-4096 print-8192 print-loop \
  agent paths-128 paths-2048 pairs-128 pairs-2048 pairs-8192 \
  case-128 case-2048 case-8192 file-tests >target/parallel.csv
```

</details>

## Inside JBash

JBash parses and executes commands itself. GNU Bash serves as a test oracle. The interpreter embeds a patched [Brush core](vendor/brush-core), the [Brush](https://github.com/reubeno/brush) parser and builtins, and a VT terminal editor.

- **Rust SIMD.** The [literal scanner](vendor/brush-core/src/literal.rs) uses NEON on Apple Silicon and checks for SSSE3 on Intel. Short inputs and unsupported CPUs take a scalar path. Use `--features rust-scan` to force scalar scanning.
- **Strings and paths.** [Simple printf formats](src/printf.rs) stream repeated string fields and separators through a bounded buffer after builtin lookup and redirection. A whole quoted `"$@"` preserves the original argument boundaries directly. The [expander](vendor/brush-core/src/expansion.rs) joins ordinary variables inside double quotes, reads positional arguments and trims literal prefixes or suffixes without building a pattern. Complex quoting, arrays, dynamic variables and side effects use the general expander.
- **Faster decisions.** The [interpreter](vendor/brush-core/src/interp.rs) reads ordinary quoted `case` variables without copying the value. It checks simple patterns such as `src/*.rs` directly. Compound patterns, case folding and fallthrough use the general matcher. [File tests](src/condition.rs) check the filesystem after builtin resolution, without reusing old results.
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

# Check the same cases with the portable scanner.
cargo test --locked --release --features rust-scan --test native
cargo build --locked --release --features rust-scan
JBASH=target/release/jbash /usr/bin/python3 tests/compat.py --bash "$GNU_BASH" --fuzz 1024
cargo build --locked --release
```

See the [previous benchmark notes](docs/performance.md) and [project history](docs/handoff.md) for the original M4 build.

---

<p align="center">
  <a href="https://github.com/JudeMurphy">Jude Murphy</a> &nbsp; / &nbsp;
  <a href="https://github.com/JudeMurphy/JTerm">JTerm</a> ·
  <strong>JBash</strong> ·
  <a href="https://github.com/JudeMurphy/JUtils">JUtils</a>
</p>
