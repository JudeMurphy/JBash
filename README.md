![JBash, a fast shell for macOS by Jude Murphy](docs/images/jbash.jpg)

**A Bash-style shell for macOS that does the work itself.** Other shells start a new program for every `cat`, `grep` and `wc`. JBash runs the common ones inside the shell.

In all four file tasks below, JBash beat **every one of the eight shells we tested**. Same output, checked byte for byte.

Count the lines in [16 files](bench/shell-results.json#L32): **JBash 8.2 ms** · Fish 38 ms · Nushell 47 ms · macOS Bash 74 ms · Zsh 75 ms

## How it compares

**Time** is the median for the whole script, startup included. **Speed** is how often it finishes per second. **Improvement** is how much faster or slower JBash is than that shell.

### [Count lines in 16 files with `cat | wc -l`](bench/shell-results.json#L32)

| Shell | Time (ms) | Speed (per s) | Improvement |
|---|---:|---:|---:|
| **JBash** | **8.2** | **123** | **Fastest** |
| Bash | 74 | 14 | 9.0× faster |
| Zsh | 75 | 13 | 9.2× faster |
| Dash | 68 | 15 | 8.3× faster |
| Ksh | 73 | 14 | 9.0× faster |
| Brush | 94 | 11 | 12× faster |
| Bash 5 | 83 | 12 | 10× faster |
| Fish | 38 | 26 | 4.7× faster |
| Nushell | 47 | 21 | 5.7× faster |

### [SHA-256 of a file](bench/shell-results.json#L182)

| Shell | Time (ms) | Speed (per s) | Improvement |
|---|---:|---:|---:|
| **JBash** | **8.9** | **113** | **Fastest** |
| Bash | 22 | 46 | 2.5× faster |
| Zsh | 22 | 45 | 2.5× faster |
| Dash | 19 | 52 | 2.2× faster |
| Ksh | 20 | 51 | 2.2× faster |
| Brush | 29 | 35 | 3.2× faster |
| Bash 5 | 30 | 34 | 3.3× faster |
| Fish | 24 | 41 | 2.7× faster |
| Nushell | 30 | 33 | 3.4× faster |

<details>
<summary><strong>Three more tasks, including the one Dash and Ksh win</strong></summary>

### [Count hits in 16 files with `grep | wc -l`](bench/shell-results.json#L82)

| Shell | Time (ms) | Speed (per s) | Improvement |
|---|---:|---:|---:|
| **JBash** | **9.4** | **107** | **Fastest** |
| Bash | 84 | 12 | 8.9× faster |
| Zsh | 84 | 12 | 9.0× faster |
| Dash | 81 | 12 | 8.7× faster |
| Ksh | 81 | 12 | 8.6× faster |
| Brush | 107 | 9.4 | 11× faster |
| Bash 5 | 94 | 11 | 10× faster |
| Fish | 57 | 17 | 6.1× faster |
| Nushell | 59 | 17 | 6.3× faster |

### [Count hits in 16 files with `grep -cF`](bench/shell-results.json#L132)

| Shell | Time (ms) | Speed (per s) | Improvement |
|---|---:|---:|---:|
| **JBash** | **8.8** | **114** | **Fastest** |
| Bash | 67 | 15 | 7.6× faster |
| Zsh | 66 | 15 | 7.6× faster |
| Dash | 57 | 17 | 6.5× faster |
| Ksh | 64 | 16 | 7.3× faster |
| Brush | 74 | 14 | 8.4× faster |
| Bash 5 | 72 | 14 | 8.3× faster |
| Fish | 46 | 22 | 5.2× faster |
| Nushell | 52 | 19 | 5.9× faster |

### [Print “ready”](bench/shell-results.json#L232)

| Shell | Time (ms) | Speed (per s) | Improvement |
|---|---:|---:|---:|
| **JBash** | **5.5** | **180** | Not first |
| Bash | 6.3 | 158 | 1.1× faster |
| Zsh | 7.0 | 142 | 1.3× faster |
| Dash | 4.2 | 239 | 1.3× slower |
| Ksh | 4.8 | 209 | 1.2× slower |
| Brush | 11 | 91 | 2.0× faster |
| Bash 5 | 14 | 69 | 2.6× faster |
| Fish | 9.1 | 110 | 1.6× faster |
| Nushell | 15 | 66 | 2.8× faster |

</details>

[Apple M3 Ultra · macOS 27.0.1 · JBash 5764784 · Bash 3.2.57 and 5.3.20 · Zsh 5.9 · Dash build 16 · Ksh 93u+ · Brush 0.5.0 · Fish 4.10.0 · Nu 0.118.0](bench/shell-results.json)

[31 randomized rounds](bench/shell-results.json) per task with a warm cache. Nushell uses its external-command syntax. Every run checked exact bytes, stderr and exit status. [Reproduce the comparison](bench/README.md).

## Why it’s fast
- A supported `cat | wc -l` counts newlines directly.
- The shell calls [JUtils](https://github.com/JudeMurphy/JUtils) in memory for common file reads.
- A persistent session reuses the shell and its working directory across commands.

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

## For AI agents
Use the [JBash skill](.agents/skills/jbash/SKILL.md) and keep a [private session](docs/session.md) per task. For file reads in Codex or Claude Code, [JUtils read-only MCP](https://github.com/JudeMurphy/JUtils/blob/main/docs/worker.md#codex-and-claude-code) grants no shell access.

## Limits
- Dash and Ksh printed “ready” faster.
- Terminal output, redirections and unsupported pipelines can require external programs.
- Bash compatibility is incomplete. Check the [compatibility matrix](docs/compatibility.md) before switching scripts.

JBash builds on [Brush](https://github.com/reubeno/brush) by Reuben Olinsky and contributors. The [patched core](vendor/brush-core) retains its [MIT license](vendor/brush-core/LICENSE).

[Shell guide](docs/guide.md) · [Earlier benchmarks](docs/benchmarks.md) · [Verification](docs/guide.md#verify)
