![JBash, a fast shell for macOS by Jude Murphy](docs/images/jbash.jpg)

**A Bash-style shell for macOS that does the work itself.** Other shells start a new program for every `cat`, `grep` and `wc`. JBash runs the common ones inside the shell.

In all four file tasks below, JBash beat **every one of the eight shells we tested**. Same output, checked byte for byte.

Count the lines in [16 files](bench/shell-results.json#L39): **JBash 9.4 ms** · Fish 77 ms · Nushell 87 ms · macOS Bash 120 ms · Zsh 120 ms

## Why use JBash

- **You write Bash.** Pipelines, functions, arrays and here documents work as you know them. Some parts [still differ](#limits).
- **Fewer programs to start.** `cat file | wc -l` is counted inside the shell, and common file reads run through [JUtils](https://github.com/JudeMurphy/JUtils) in memory, also a `jutils batch` with several reads.
- **It is checked.** Every benchmark below compares output, errors and exit status.

## For AI agents

Agents send hundreds of small commands, and each one normally starts a shell and its tools again. JBash removes both costs:

- **One command:** `jbash -c '...'` runs the common reads without starting other programs.
- **Many commands:** a [session](docs/session.md) stays open and keeps its folder and variables. With 100 agents at once it answered **25,534 commands per second**, starting JBash each time reached 2,129 ([M4 MacBook Air](docs/benchmarks.md)).
- **Clear answers:** a session replies in JSON with status, output, errors and current folder, and runs up to four independent jobs at once.

Paste this into your `AGENTS.md` or `CLAUDE.md`:

```text
Use JBash for shell commands: jbash -c '...'
Put related reads into one call instead of several.
Fall back to the project's shell when a script needs something JBash does not support.
```

There is a [skill](.agents/skills/jbash/SKILL.md) for Codex and Claude Code. If an agent only needs to read files, the [JUtils MCP server](https://github.com/JudeMurphy/JUtils/blob/main/docs/worker.md#codex-and-claude-code) gives it no shell at all.

## Why it beats the others

Speed is one half, measured [below](#how-it-compares). The other half is what an agent gets back. We checked Bash 3.2 and 5.3, Zsh, Dash, Ksh, Brush, Fish and Nushell in the versions named under the tables.

|You need|JBash|The others|
|---|---|---|
|**Small pipelines**|`cat`, `grep` and `wc` run inside the shell|They start a program for each part. Nushell has its own commands instead|
|**Several file reads**|A `jutils batch` runs inside the shell|A program start for each read|
|**A session for agents**|JSON in, JSON out: status, output, errors and folder for every command|Nushell has an MCP server, the others have nothing like it|
|**Jobs side by side**|Up to four, answers stay separate and in order|Bash has `&` and `wait`, but the output mixes. Nushell has `par-each`|
|**Your Bash scripts**|Bash syntax, with [known gaps](#limits)|Bash runs all of them. Fish and Nushell have their own language|

**Where they win:** Dash starts faster and answers trivial commands faster in an open session. Bash is the safe choice for a script that must behave exactly like Bash.

## How it compares

**Time** is the median for the whole script, startup included. **Speed** is how often it finishes per second. The last column compares each shell with JBash.

### [Count lines in 16 files with `cat | wc -l`](bench/shell-results.json#L39)

| Shell | Time (ms) | Speed (per s) | vs JBash |
|---|---:|---:|---:|
| **JBash** | **9.4** | **107** | **Fastest** |
| Bash | 120 | 8.4 | 13× slower |
| Zsh | 120 | 8.4 | 13× slower |
| Dash | 115 | 8.7 | 12× slower |
| Ksh | 117 | 8.5 | 13× slower |
| Brush | 198 | 5.1 | 21× slower |
| Bash 5 | 167 | 6.0 | 18× slower |
| Fish | 77 | 13 | 8.2× slower |
| Nushell | 87 | 11 | 9.3× slower |

### [SHA-256 of a file](bench/shell-results.json#L192)

| Shell | Time (ms) | Speed (per s) | vs JBash |
|---|---:|---:|---:|
| **JBash** | **9.7** | **103** | **Fastest** |
| Bash | 28 | 35 | 2.9× slower |
| Zsh | 34 | 29 | 3.5× slower |
| Dash | 24 | 41 | 2.5× slower |
| Ksh | 29 | 34 | 3.0× slower |
| Brush | 41 | 24 | 4.2× slower |
| Bash 5 | 46 | 22 | 4.7× slower |
| Fish | 38 | 26 | 3.9× slower |
| Nushell | 48 | 21 | 4.9× slower |

<details>
<summary><strong>Three more tasks, including the one Dash wins</strong></summary>

### [Count hits in 16 files with `grep | wc -l`](bench/shell-results.json#L90)

| Shell | Time (ms) | Speed (per s) | vs JBash |
|---|---:|---:|---:|
| **JBash** | **8.8** | **114** | **Fastest** |
| Bash | 120 | 8.4 | 14× slower |
| Zsh | 133 | 7.5 | 15× slower |
| Dash | 124 | 8.0 | 14× slower |
| Ksh | 143 | 7.0 | 16× slower |
| Brush | 161 | 6.2 | 18× slower |
| Bash 5 | 139 | 7.2 | 16× slower |
| Fish | 80 | 12 | 9.1× slower |
| Nushell | 80 | 13 | 9.1× slower |

### [Count hits in 16 files with `grep -cF`](bench/shell-results.json#L141)

| Shell | Time (ms) | Speed (per s) | vs JBash |
|---|---:|---:|---:|
| **JBash** | **8.5** | **117** | **Fastest** |
| Bash | 109 | 9.2 | 13× slower |
| Zsh | 94 | 11 | 11× slower |
| Dash | 92 | 11 | 11× slower |
| Ksh | 95 | 11 | 11× slower |
| Brush | 126 | 7.9 | 15× slower |
| Bash 5 | 123 | 8.1 | 14× slower |
| Fish | 73 | 14 | 8.6× slower |
| Nushell | 76 | 13 | 8.8× slower |

### [Print “ready”](bench/shell-results.json#L243)

| Shell | Time (ms) | Speed (per s) | vs JBash |
|---|---:|---:|---:|
| **JBash** | **6.8** | **147** | Not first |
| Bash | 6.5 | 155 | tie |
| Zsh | 10 | 100 | 1.5× slower |
| Dash | 5.7 | 175 | 1.2× faster |
| Ksh | 6.3 | 158 | tie |
| Brush | 15 | 67 | 2.2× slower |
| Bash 5 | 21 | 49 | 3.0× slower |
| Fish | 12 | 81 | 1.8× slower |
| Nushell | 21 | 48 | 3.1× slower |

</details>

[Apple M3 Ultra · macOS 27.0.1 · JBash dc2a881 with JUtils fa72594 · Bash 3.2.57 and 5.3.20 · Zsh 5.9 · Dash build 16 · Ksh 93u+ · Brush 0.5.0 · Fish 4.10.0 · Nu 0.118.0](bench/shell-results.json)

[31 randomized rounds](bench/shell-results.json) per task with a warm cache. Nushell uses its external-command syntax. Every run checked exact bytes, stderr and exit status. [Reproduce the comparison](bench/README.md). Other work kept the Mac busy during this run (load average 57 on 32 cores at the start), so times are higher than on an idle Mac. All tools ran under the same conditions in shuffled order.

## Install
With rustup and the Xcode Command Line Tools, build from sibling checkouts.

```sh
git clone https://github.com/JudeMurphy/JUtils.git
git clone https://github.com/JudeMurphy/JBash.git
cd JBash && cargo install --locked --path .
```

Count matching lines in the shell’s source with captured output.

```sh
printf 'Lines containing fn: %s\n' "$(jbash -c 'grep -F fn src/main.rs | wc -l')"
```

## Limits
- Dash prints “ready” about 1 ms faster. macOS Bash and Ksh are level with JBash there. In very short scripts this start-up time decides. An open Dash session also answers trivial commands faster.
- Terminal output, redirections and unsupported pipelines can require external programs.
- JBash is not a full replacement for Bash. `select` does not work, a `coproc` that does not end by itself makes the script hang, and a `RETURN` trap set inside a function does not run. Shell code in the background, such as `( … ; … ) &`, ends with the script, so `wait` for it. An `EXIT` trap does not run when a signal ends the shell. `umask` and `ulimit` inside `( )`, `$( )` or a pipe also change the main script, so set them back. Namerefs, `disown`, `SECONDS=` and `RANDOM=` behave differently. `! exit 3` and `printf %d abc` return 0, some other failures return another exit code than in Bash, and error messages have other words. The [compatibility page](docs/compatibility.md) has the details. Use Bash for scripts that need these.

JBash builds on [Brush](https://github.com/reubeno/brush) by Reuben Olinsky and contributors. The [patched core](vendor/brush-core) retains its [MIT license](vendor/brush-core/LICENSE).

[Shell guide](docs/guide.md) · [Earlier benchmarks](docs/benchmarks.md) · [Verification](docs/guide.md#verify)
