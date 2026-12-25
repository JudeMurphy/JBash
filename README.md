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

On an M4 MacBook Air, appending 8,192 chunks to one associative array entry fell from **4.39 s to 12.18 ms**. That’s **360.12×** the previous speed for that 8 MiB report. A standalone `printf ready` improved **1.53×**. [See all 39 workloads](#m4-benchmarks).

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

Both the universal build and the scalar scanner build matched GNU Bash 5.3.20 in **1,213 comparisons each**. The [test suite](tests/compat.py) checks stdout, stderr, exit status and filesystem changes across 189 fixed cases and 1,024 generated cases. See the [compatibility matrix](docs/compatibility.md) before relying on JBash for a script.

## M4 benchmarks

The baseline is [8a25f28](https://github.com/JudeMurphy/JBash/commit/8a25f28). Both executables are universal builds running natively on the same M4 MacBook Air.

### Building reports in arrays

One script appends a 1 KiB string to the same array element in a loop, then prints the complete report. The old implementation copied the growing string at each step. The [new implementation](vendor/brush-core/src/variables.rs) grows the string in place and reuses its capacity. The largest associative run reduced peak RSS from **540 MiB to 40.25 MiB**.

| Array | Output | JBash ms | 8a25f28 ms | Speedup | GNU Bash ms | vs GNU Bash |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Indexed | 128 KiB | 2.72 | 2.80 | 1.03× | 6.63 | 2.44× |
| Indexed | 1 MiB | 4.31 | 13.90 | **3.23×** | 87.36 | 20.29× |
| Indexed | 4 MiB | 8.62 | 321.48 | **37.30×** | 1,239.56 | 143.84× |
| Indexed | 8 MiB | 13.39 | 1,369.57 | **102.32×** | 5,318.36 | 397.32× |
| Associative | 128 KiB | 2.85 | 3.25 | 1.14× | 6.86 | 2.41× |
| Associative | 1 MiB | 4.05 | 22.73 | **5.62×** | 87.25 | 21.55× |
| Associative | 4 MiB | 7.90 | 679.58 | **85.98×** | 1,238.53 | 156.70× |
| Associative | 8 MiB | 12.18 | 4,387.66 | **360.12×** | 5,335.52 | 437.91× |

These are single-session stress tests. Five measured runs follow a warm-up at each size, with a byte-for-byte output check before timing. GNU Bash 5.3.20 supports both array kinds. The system Bash 3.2 lacks associative arrays. [All array measurements](bench/results/assembly.csv).

### Single session

![Time to print a literal, a list of 8,192 strings and 4,096 pairs on Apple M4. The table below includes timings for both builds.](docs/images/printing.svg)

Across these 31 workloads, the median speedup over the prior release was **1.01×**. Standalone string printing improved 1.44–1.55×. The agent script improved 2%, warm startup took 1% longer and the largest log search took 5% longer. That search still ran 24.81× as fast as Ksh, the quickest rival on this workload.

Times are medians. Speedups divide the previous build’s or fastest rival’s time by JBash time. A value below 1× means JBash took longer.

| Workload | JBash ms | 8a25f28 ms | Speedup | Fastest rival ms | vs rival |
| --- | ---: | ---: | ---: | ---: | ---: |
| New home, no-op | 1.69 | 1.62 | 0.96× | Dash 0.98 | 0.58× |
| Warm no-op | 1.60 | 1.58 | 0.99× | Dash 0.90 | 0.56× |
| Print ready | 1.61 | 2.48 | 1.53× | Dash 0.92 | 0.57× |
| 100 loop iterations | 2.82 | 2.78 | 0.99× | Dash 1.11 | 0.40× |
| Syntax check | 2.19 | 2.14 | 0.98× | Dash 1.00 | 0.46× |
| 48 paired expansions | 2.53 | 2.47 | 0.98× | Dash 1.02 | 0.40× |
| 128 literal paths | 2.78 | 2.84 | 1.02× | Dash 1.06 | 0.38× |
| Three-stage pipeline | 3.80 | 3.67 | 0.96× | Dash 2.49 | 0.65× |
| Five external commands | 7.17 | 6.91 | 0.96× | Dash 6.25 | 0.87× |
| Run large script | 3.29 | 3.38 | 1.03× | Dash 1.40 | 0.42× |
| Agent script | 6.93 | 7.08 | 1.02× | Dash 5.87 | 0.85× |
| 32 paths | 3.73 | 3.79 | 1.01× | Dash 2.78 | 0.75× |
| 512 paths | 7.05 | 7.09 | 1.01× | Dash 34.87 | **4.95×** |
| 1,024 paths | 10.86 | 10.67 | 0.98× | Dash 114.57 | **10.55×** |
| 128 log lines | 3.80 | 3.69 | 0.97× | Ksh 3.68 | 0.97× |
| 1,024 log lines | 4.15 | 4.30 | 1.04× | Ksh 9.49 | 2.29× |
| 4,096 log lines | 4.76 | 4.86 | 1.02× | Ksh 29.01 | **6.09×** |
| Print 128 arguments | 1.59 | 2.41 | 1.51× | Dash 0.95 | 0.59× |
| Print 4,096 arguments | 2.07 | 3.17 | 1.53× | Dash 1.93 | 0.93× |
| Print 8,192 arguments | 2.52 | 3.90 | 1.55× | Ksh 2.86 | 1.13× |
| 1,024 calls to printf | 4.37 | 4.32 | 0.99× | Ksh 1.85 | 0.42× |
| Build 128 paths | 2.57 | 2.57 | 1.00× | Dash 1.09 | 0.42× |
| Build 2,048 paths | 5.99 | 5.98 | 1.00× | Ksh 1.99 | 0.33× |
| Format 64 pairs | 1.59 | 2.33 | 1.46× | Dash 0.91 | 0.57× |
| Format 1,024 pairs | 1.83 | 2.63 | 1.44× | Dash 1.27 | 0.70× |
| Format 4,096 pairs | 2.40 | 3.57 | 1.49× | Dash 2.29 | 0.95× |
| Filter 128 paths | 2.56 | 2.71 | 1.06× | Dash 1.07 | 0.42× |
| Filter 2,048 paths | 5.86 | 5.91 | 1.01× | Ksh 2.72 | 0.46× |
| Filter 8,192 paths | 16.46 | 16.52 | 1.00× | Ksh 7.38 | 0.45× |
| 1,024 file tests | 6.32 | 6.30 | 1.00× | Ksh 2.00 | 0.32× |
| 32,768 log lines | 7.97 | 7.62 | 0.96× | Ksh 197.71 | **24.81×** |

### Parallel sessions

Each column compares median wall time at the same concurrency. Each session runs a fresh process.

| Task | vs previous at 8 | 16 | 30 | vs fastest rival at 8 | 16 | 30 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Warm no-op | 0.91× | 0.94× | 1.05× | 0.60× | 0.60× | 0.59× |
| Print ready | 1.49× | 1.48× | 1.55× | 0.61× | 0.62× | 0.59× |
| Print 128 arguments | 1.55× | 1.45× | 1.49× | 0.64× | 0.63× | 0.57× |
| Print 8,192 arguments | 1.48× | 1.52× | 1.61× | 1.13× | 1.15× | 1.15× |
| Format 1,024 pairs | 1.56× | 1.46× | 1.57× | 0.75× | 0.72× | 0.72× |
| Format 4,096 pairs | 1.44× | 1.61× | 1.67× | 0.91× | 0.94× | 0.96× |
| Agent script | 0.98× | 0.99× | 0.99× | 0.96× | 1.01× | 1.01× |
| Filter 2,048 paths | 1.01× | 0.97× | 1.02× | 0.21× | 0.18× | 0.17× |

[Single-session data](bench/results/basics.csv) · [Parallel data](bench/results/parallel.csv) · [Earlier charts and results](https://github.com/JudeMurphy/JBash/blob/8a25f28/README.md#m4-benchmarks) · [Scanner timings](bench/results/universal-scan.txt)

### How to reproduce

The [runner](bench/run.py) checks output, diagnostics and status before timing. It shuffles the shell order each round with OS caches enabled. Outside the array stress tests, each warm test has one warm-up and 13 measured batches at one session or nine at higher concurrency. Fresh-home runs use five new home directories without a warm-up. CSVs include p95 latency, CPU time and peak RSS.

Each shell gets the same scripts and fixtures. The agent script checks, searches and reads source, enumerates paths, sorts and counts lines. The three argument tests call `printf '%s\n' "$@"` once. The loop calls it once per path. The build tests expand `"$root/$p.$ext"` inside a loop. Pair formatting uses `printf '%s:%s\n' "$@"` with two arguments per record. The filters use `case` to select Rust and Python source paths, then print each match. File tests check 1,024 existing and missing paths. Log searches make 128 literal queries per file with 64 hits and 64 misses. Timed output goes to `/dev/null`, so these numbers exclude terminal rendering.

Tested December 25, 2026 on an Apple M4, 10 cores, 24 GiB, macOS 26.6.2 (25G83). Both JBash builds ran their ARM64 slice. Competitors were macOS Bash 3.2.57, GNU Bash 5.3.20, Zsh 5.9, system Dash and Ksh 93u+ 2012-08-01.

<details>
<summary>Run the paired benchmarks</summary>

Build the universal release above and provide a trusted GNU Bash 5.3.20 at `target/oracle/bash53`.

```sh
old=$(mktemp -d "$PWD/target/previous.XXXXXX")
git archive 8a25f28 | tar -xf - -C "$old"
(cd "$old" && ./scripts/release.sh)
export JBASH=target/universal/jbash
python3 bench/run.py --compare "$old/target/universal/jbash" \
  --shells jbash compare mac-bash gnu-bash zsh dash ksh --sessions 1 --repeats 13 \
  --cases fresh-home warm warm-print builtins parse expand literals pipeline external large \
  agent names-small names names-large log-small log-medium log print-128 print-4096 print-8192 print-loop \
  paths-128 paths-2048 pairs-128 pairs-2048 pairs-8192 \
  case-128 case-2048 case-8192 file-tests log-large >target/single.csv
python3 bench/run.py --compare "$old/target/universal/jbash" \
  --shells jbash compare mac-bash gnu-bash zsh dash ksh --sessions 8 16 30 --repeats 9 \
  --cases warm warm-print print-128 print-8192 pairs-2048 pairs-8192 agent case-2048 >target/parallel.csv
python3 bench/run.py --compare "$old/target/universal/jbash" \
  --shells jbash compare gnu-bash --sessions 1 --repeats 5 \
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
