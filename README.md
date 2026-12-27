![JBash, a fast shell for macOS by Jude Murphy](docs/images/jbash.jpg)

**A Bash-style shell for macOS that does the work itself.** Other shells start a new program for every `cat`, `grep` and `wc`. JBash runs the common ones inside the shell.

In all four file tasks below, JBash beat **every one of the eight shells we tested**. Same output, checked byte for byte.

Count the lines in [16 files](bench/shell-results.json#L32): **JBash 6.9 ms** · Fish 29 ms · Nushell 36 ms · macOS Bash 59 ms · Zsh 61 ms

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
| **JBash** | **6.9** | **145** | **Fastest** |
| Bash | 59 | 17 | 8.6× slower |
| Zsh | 61 | 16 | 8.9× slower |
| Dash | 58 | 17 | 8.4× slower |
| Ksh | 57 | 18 | 8.3× slower |
| Brush | 76 | 13 | 11× slower |
| Bash 5 | 67 | 15 | 9.8× slower |
| Fish | 29 | 34 | 4.2× slower |
| Nushell | 36 | 28 | 5.2× slower |

### [SHA-256 of a file](bench/shell-results.json#L182)

| Shell | Time (ms) | Speed (per s) | vs JBash |
|---|---:|---:|---:|
| **JBash** | **5.8** | **173** | **Fastest** |
| Bash | 17 | 57 | 3.0× slower |
| Zsh | 18 | 55 | 3.1× slower |
| Dash | 16 | 62 | 2.8× slower |
| Ksh | 17 | 59 | 2.9× slower |
| Brush | 22 | 45 | 3.8× slower |
| Bash 5 | 23 | 43 | 4.0× slower |
| Fish | 19 | 52 | 3.3× slower |
| Nushell | 24 | 41 | 4.2× slower |

<details>
<summary><strong>Three more tasks, including the one Dash and Ksh win</strong></summary>

### [Count hits in 16 files with `grep | wc -l`](bench/shell-results.json#L82)

| Shell | Time (ms) | Speed (per s) | vs JBash |
|---|---:|---:|---:|
| **JBash** | **6.0** | **167** | **Fastest** |
| Bash | 55 | 18 | 9.2× slower |
| Zsh | 57 | 18 | 9.4× slower |
| Dash | 51 | 20 | 8.5× slower |
| Ksh | 53 | 19 | 8.8× slower |
| Brush | 67 | 15 | 11× slower |
| Bash 5 | 61 | 16 | 10× slower |
| Fish | 30 | 33 | 5.1× slower |
| Nushell | 33 | 30 | 5.6× slower |

### [Count hits in 16 files with `grep -cF`](bench/shell-results.json#L132)

| Shell | Time (ms) | Speed (per s) | vs JBash |
|---|---:|---:|---:|
| **JBash** | **5.8** | **172** | **Fastest** |
| Bash | 41 | 24 | 7.1× slower |
| Zsh | 40 | 25 | 6.9× slower |
| Dash | 37 | 27 | 6.4× slower |
| Ksh | 38 | 26 | 6.6× slower |
| Brush | 46 | 22 | 7.9× slower |
| Bash 5 | 47 | 21 | 8.0× slower |
| Fish | 25 | 40 | 4.3× slower |
| Nushell | 29 | 34 | 5.0× slower |

### [Print “ready”](bench/shell-results.json#L232)

| Shell | Time (ms) | Speed (per s) | vs JBash |
|---|---:|---:|---:|
| **JBash** | **3.6** | **276** | Not first |
| Bash | 4.0 | 249 | 1.1× slower |
| Zsh | 4.2 | 236 | 1.2× slower |
| Dash | 2.8 | 362 | 1.3× faster |
| Ksh | 3.2 | 315 | 1.1× faster |
| Brush | 6.5 | 153 | 1.8× slower |
| Bash 5 | 9.3 | 108 | 2.6× slower |
| Fish | 5.5 | 181 | 1.5× slower |
| Nushell | 9.9 | 101 | 2.7× slower |

</details>

[Apple M3 Ultra · macOS 27.0.1 · JBash 073cc34 · Bash 3.2.57 and 5.3.20 · Zsh 5.9 · Dash build 16 · Ksh 93u+ · Brush 0.5.0 · Fish 4.10.0 · Nu 0.118.0](bench/shell-results.json)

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

JBash builds on [Brush](https://github.com/reubeno/brush) by Reuben Olinsky and contributors. The patched [core](vendor/brush-core) and [parser](vendor/brush-parser) retain their [MIT license](vendor/brush-core/LICENSE).

[Shell guide](docs/guide.md) · [Earlier benchmarks](docs/benchmarks.md) · [Verification](docs/guide.md#verify)
