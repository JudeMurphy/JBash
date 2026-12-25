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

On an M4 MacBook Air, JBash printed 8,192 paths in **2.52 ms**. That’s **4.48× the speed of GNU Bash** and **1.13× the speed of Ksh**, the closest competitor on this task. [Compare six shells](#single-session) or [see all 39 workloads](#m4-benchmarks).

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

Both the universal build and the scalar scanner build matched GNU Bash 5.3.20 in **1,213 comparisons each**. The [Rust test suite](examples/compat.rs) checks stdout, stderr, exit status and filesystem changes across 189 fixed cases and 1,024 generated cases. See the [compatibility matrix](docs/compatibility.md) before relying on JBash for a script.

## M4 benchmarks

The universal JBash binary ran natively on a 10-core M4 MacBook Air with 24 GiB of memory and macOS 26.6.2 (25G83) on December 25, 2026. The competing shells were macOS Bash 3.2.57, GNU Bash 5.3.20, Zsh 5.9, system Dash and Ksh 93u+ 2012-08-01.

Times are medians in milliseconds, including process startup. Each speedup divides the named shell’s time by JBash’s time for the same task. Below 1× means the named shell finished first.

### Single session

![JBash speedups against five shells on Apple M4. Searching 32,768 log lines took macOS Bash 69.46×, GNU Bash 89.27×, Zsh 98.86×, Dash 98.12× and Ksh 24.81× as long as JBash. Dash and Ksh beat JBash on a single literal and on 4,096 pairs.](docs/images/shells.svg)

For 128 searches across 32,768 log lines, JBash took **7.97 ms**. Ksh, the fastest competitor, took **197.71 ms**. Dash led on a single literal at 0.92 ms to JBash’s 1.61 ms. The chart shows all five competitors. The single-session and parallel tables use the fastest competitor for each workload and session count.

<details>
<summary>All 31 single-session workloads</summary>

| Workload | JBash ms | Fastest rival ms | vs rival |
| --- | ---: | ---: | ---: |
| New home, no-op | 1.69 | Dash 0.98 | 0.58× |
| Warm no-op | 1.60 | Dash 0.90 | 0.56× |
| Print ready | 1.61 | Dash 0.92 | 0.57× |
| 100 loop iterations | 2.82 | Dash 1.11 | 0.40× |
| Syntax check | 2.19 | Dash 1.00 | 0.46× |
| 48 paired expansions | 2.53 | Dash 1.02 | 0.40× |
| 128 literal paths | 2.78 | Dash 1.06 | 0.38× |
| Three-stage pipeline | 3.80 | Dash 2.49 | 0.65× |
| Five external commands | 7.17 | Dash 6.25 | 0.87× |
| Run large script | 3.29 | Dash 1.40 | 0.42× |
| Agent script | 6.93 | Dash 5.87 | 0.85× |
| 32 paths | 3.73 | Dash 2.78 | 0.75× |
| 512 paths | 7.05 | Dash 34.87 | **4.95×** |
| 1,024 paths | 10.86 | Dash 114.57 | **10.55×** |
| 128 log lines | 3.80 | Ksh 3.68 | 0.97× |
| 1,024 log lines | 4.15 | Ksh 9.49 | 2.29× |
| 4,096 log lines | 4.76 | Ksh 29.01 | **6.09×** |
| Print 128 arguments | 1.59 | Dash 0.95 | 0.59× |
| Print 4,096 arguments | 2.07 | Dash 1.93 | 0.93× |
| Print 8,192 arguments | 2.52 | Ksh 2.86 | 1.13× |
| 1,024 calls to printf | 4.37 | Ksh 1.85 | 0.42× |
| Build 128 paths | 2.57 | Dash 1.09 | 0.42× |
| Build 2,048 paths | 5.99 | Ksh 1.99 | 0.33× |
| Format 64 pairs | 1.59 | Dash 0.91 | 0.57× |
| Format 1,024 pairs | 1.83 | Dash 1.27 | 0.70× |
| Format 4,096 pairs | 2.40 | Dash 2.29 | 0.95× |
| Filter 128 paths | 2.56 | Dash 1.07 | 0.42× |
| Filter 2,048 paths | 5.86 | Ksh 2.72 | 0.46× |
| Filter 8,192 paths | 16.46 | Ksh 7.38 | 0.45× |
| 1,024 file tests | 6.32 | Ksh 2.00 | 0.32× |
| 32,768 log lines | 7.97 | Ksh 197.71 | **24.81×** |

</details>

### Parallel sessions

Each session runs a fresh process. The first three numeric columns show median time per JBash process. Each ratio uses the same number of concurrent sessions for both shells.

| Task | 8 sessions (ms) | 16 (ms) | 30 (ms) | vs rival at 8 | 16 | 30 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Warm no-op | 2.68 | 4.37 | 7.69 | 0.60× | 0.60× | 0.59× |
| Print ready | 2.59 | 4.39 | 7.52 | 0.61× | 0.62× | 0.59× |
| Print 128 arguments | 2.55 | 4.37 | 7.97 | 0.64× | 0.63× | 0.57× |
| Print 8,192 arguments | 3.73 | 5.89 | 10.22 | 1.13× | 1.15× | 1.15× |
| Format 1,024 pairs | 2.81 | 4.67 | 7.71 | 0.75× | 0.72× | 0.72× |
| Format 4,096 pairs | 3.67 | 5.55 | 9.78 | 0.91× | 0.94× | 0.96× |
| Agent script | 12.58 | 22.92 | 44.60 | 0.96× | 1.01× | 1.01× |
| Filter 2,048 paths | 20.03 | 35.82 | 67.01 | 0.21× | 0.18× | 0.17× |

### Building reports in arrays

This stress test appends 1 KiB chunks to a single array element, then prints the entire report. [JBash grows the string in place](vendor/brush-core/src/variables.rs) and reuses its capacity. The 8 MiB associative array case used **40.25 MiB** of peak resident memory.

| Array | Output | JBash ms | GNU Bash ms | vs GNU Bash |
| --- | ---: | ---: | ---: | ---: |
| Indexed | 128 KiB | 2.72 | 6.63 | 2.44× |
| Indexed | 1 MiB | 4.31 | 87.36 | 20.29× |
| Indexed | 4 MiB | 8.62 | 1,239.56 | 143.84× |
| Indexed | 8 MiB | 13.39 | 5,318.36 | 397.32× |
| Associative | 128 KiB | 2.85 | 6.86 | 2.41× |
| Associative | 1 MiB | 4.05 | 87.25 | 21.55× |
| Associative | 4 MiB | 7.90 | 1,238.53 | 156.70× |
| Associative | 8 MiB | 12.18 | 5,335.52 | 437.91× |

The array tests compare JBash with GNU Bash 5.3.20. The system Bash 3.2 lacks associative arrays. The runner checks the output byte for byte, then performs one warm-up and five timed runs per size in a single session.

[Single-session data](bench/results/basics.csv) · [Parallel data](bench/results/parallel.csv) · [Array data](bench/results/assembly.csv)

### How to reproduce

When refreshing results, replace the headline timings, tables and chart together using only the current release and its matched competitors.

The published CSVs came from the [original driver](https://github.com/JudeMurphy/JBash/blob/fa6b90aaf25be69d971ae33f06e242d888d48f7b/bench/run.py). The [Rust runner](examples/bench.rs) uses the same [workloads](bench/cases.rs), seeded shell order and CSV fields. It uses persistent worker threads to launch shells with `posix_spawn` and collect resource usage with `wait4`. Driver overhead can affect timings, so measure all shells together.

The runner checks output, diagnostics and exit status before timing and shuffles shell order each round with OS caches enabled. Outside the array stress tests, each warm test has one warm-up and 13 measured batches at one session or nine at higher concurrency. Fresh-home runs use five new home directories without a warm-up. CSVs include p95 latency, CPU time and peak RSS.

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
```

</details>

## Inside JBash

A plain noninteractive `-c` can print a bare literal or a single-quoted string format with `"$@"` without constructing a shell session. Startup hooks, imported functions, redirects, shell options and complex commands still take the interpreter path. If the environment omits the shell or home directory, JBash can read the account record by UID without a second lookup by name.

JBash parses and executes commands itself. GNU Bash serves as a test oracle. The interpreter embeds a patched [Brush core](vendor/brush-core), the [Brush](https://github.com/reubeno/brush) parser and builtins, and a VT terminal editor.

- **Rust SIMD.** The [literal scanner](vendor/brush-core/src/literal.rs) uses NEON on Apple Silicon and checks for SSSE3 on Intel. Short inputs and unsupported CPUs take a scalar path. Use `--features rust-scan` to force scalar scanning.
- **Strings and paths.** [Simple printf formats](src/printf.rs) stream repeated string fields and separators through a bounded buffer after builtin lookup and redirection. A whole quoted `"$@"` preserves the original argument boundaries directly. The [expander](vendor/brush-core/src/expansion.rs) joins ordinary variables inside double quotes, reads positional arguments and trims literal prefixes or suffixes without building a pattern. Complex quoting, arrays, dynamic variables and side effects use the general expander.
- **Faster decisions.** The [interpreter](vendor/brush-core/src/interp.rs) reads ordinary quoted `case` variables without copying the value. It checks simple patterns such as `src/*.rs` directly. Compound patterns, case folding and fallthrough use the general matcher. [File tests](src/condition.rs) check the filesystem after builtin resolution, without reusing old results.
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
