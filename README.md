![JBash, a fast shell for macOS by Jude Murphy](docs/images/jbash.jpg)

**A Bash-style shell for macOS that does the work itself.** Other shells start a new program for every `cat`, `grep` and `wc`. JBash runs the common ones inside the shell.

In all four file tasks below, JBash beat **every one of the eight shells we tested**. Same output, checked byte for byte.

Count the lines in [16 files](bench/shell-results.json#L32): **JBash 8.2 ms** · Fish 38 ms · Nushell 47 ms · macOS Bash 74 ms · Zsh 75 ms

## Why use JBash

- **Your scripts stay Bash.** Write the pipelines you already write. Check the [compatibility matrix](docs/compatibility.md) before switching.
- **Fewer programs to start.** `cat file | wc -l` is counted inside the shell, and common file reads run through [JUtils](https://github.com/JudeMurphy/JUtils) in memory.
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

## How it compares

**Time** is the median for the whole script, startup included. **Speed** is how often it finishes per second. The last column compares each shell with JBash.

### [Count lines in 16 files with `cat | wc -l`](bench/shell-results.json#L32)

| Shell | Time (ms) | Speed (per s) | vs JBash |
|---|---:|---:|---:|
| **JBash** | **8.2** | **123** | **Fastest** |
| Bash | 74 | 14 | 9.0× slower |
| Zsh | 75 | 13 | 9.2× slower |
| Dash | 68 | 15 | 8.3× slower |
| Ksh | 73 | 14 | 9.0× slower |
| Brush | 94 | 11 | 12× slower |
| Bash 5 | 83 | 12 | 10× slower |
| Fish | 38 | 26 | 4.7× slower |
| Nushell | 47 | 21 | 5.7× slower |

### [SHA-256 of a file](bench/shell-results.json#L182)

| Shell | Time (ms) | Speed (per s) | vs JBash |
|---|---:|---:|---:|
| **JBash** | **8.9** | **113** | **Fastest** |
| Bash | 22 | 46 | 2.5× slower |
| Zsh | 22 | 45 | 2.5× slower |
| Dash | 19 | 52 | 2.2× slower |
| Ksh | 20 | 51 | 2.2× slower |
| Brush | 29 | 35 | 3.2× slower |
| Bash 5 | 30 | 34 | 3.3× slower |
| Fish | 24 | 41 | 2.7× slower |
| Nushell | 30 | 33 | 3.4× slower |

<details>
<summary><strong>Three more tasks, including the one Dash and Ksh win</strong></summary>

### [Count hits in 16 files with `grep | wc -l`](bench/shell-results.json#L82)

| Shell | Time (ms) | Speed (per s) | vs JBash |
|---|---:|---:|---:|
| **JBash** | **9.4** | **107** | **Fastest** |
| Bash | 84 | 12 | 8.9× slower |
| Zsh | 84 | 12 | 9.0× slower |
| Dash | 81 | 12 | 8.7× slower |
| Ksh | 81 | 12 | 8.6× slower |
| Brush | 107 | 9.4 | 11× slower |
| Bash 5 | 94 | 11 | 10× slower |
| Fish | 57 | 17 | 6.1× slower |
| Nushell | 59 | 17 | 6.3× slower |

### [Count hits in 16 files with `grep -cF`](bench/shell-results.json#L132)

| Shell | Time (ms) | Speed (per s) | vs JBash |
|---|---:|---:|---:|
| **JBash** | **8.8** | **114** | **Fastest** |
| Bash | 67 | 15 | 7.6× slower |
| Zsh | 66 | 15 | 7.6× slower |
| Dash | 57 | 17 | 6.5× slower |
| Ksh | 64 | 16 | 7.3× slower |
| Brush | 74 | 14 | 8.4× slower |
| Bash 5 | 72 | 14 | 8.3× slower |
| Fish | 46 | 22 | 5.2× slower |
| Nushell | 52 | 19 | 5.9× slower |

### [Print “ready”](bench/shell-results.json#L232)

| Shell | Time (ms) | Speed (per s) | vs JBash |
|---|---:|---:|---:|
| **JBash** | **5.5** | **180** | Not first |
| Bash | 6.3 | 158 | 1.1× slower |
| Zsh | 7.0 | 142 | 1.3× slower |
| Dash | 4.2 | 239 | 1.3× faster |
| Ksh | 4.8 | 209 | 1.2× faster |
| Brush | 11 | 91 | 2.0× slower |
| Bash 5 | 14 | 69 | 2.6× slower |
| Fish | 9.1 | 110 | 1.6× slower |
| Nushell | 15 | 66 | 2.8× slower |

</details>

[Apple M3 Ultra · macOS 27.0.1 · JBash 5764784 · Bash 3.2.57 and 5.3.20 · Zsh 5.9 · Dash build 16 · Ksh 93u+ · Brush 0.5.0 · Fish 4.10.0 · Nu 0.118.0](bench/shell-results.json)

[31 randomized rounds](bench/shell-results.json) per task with a warm cache. Nushell uses its external-command syntax. Every run checked exact bytes, stderr and exit status. [Reproduce the comparison](bench/README.md).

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
- Dash and Ksh printed “ready” faster. An open Dash session also answers trivial commands faster.
- Terminal output, redirections and unsupported pipelines can require external programs.
- Bash compatibility is incomplete.

JBash builds on [Brush](https://github.com/reubeno/brush) by Reuben Olinsky and contributors. The [patched core](vendor/brush-core) retains its [MIT license](vendor/brush-core/LICENSE).

[Shell guide](docs/guide.md) · [Earlier benchmarks](docs/benchmarks.md) · [Verification](docs/guide.md#verify)
