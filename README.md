![JBash, a fast shell for macOS by Jude Murphy](https://raw.githubusercontent.com/JudeMurphy/JBash/main/docs/images/jbash.jpg)

**A Bash-style shell for macOS that does the work itself.** Other shells start a new program for every `cat`, `grep` and `wc`. JBash runs the common ones inside the shell.

In all four file tasks below, JBash beat **every one of the eight shells we tested**. Same output, checked byte for byte.

Count the lines in [16 files](bench/shell-results.json#L32): **JBash 8.2 ms** · Fish 38 ms · Nushell 47 ms · macOS Bash 74 ms · Zsh 75 ms

## How it compares

**Time** is the median for the whole script, startup included. **Speed** is how often it finishes per second. **Improvement** is how much faster or slower JBash is than that shell.

### [Count lines in 16 files with `cat | wc -l`](bench/shell-results.json#L32)

| Shell | Time | Speed | Improvement |
|---|---:|---:|---:|
| **JBash** | **8.2 ms** | **123/s** | **Fastest** |
| Bash | 74 ms | 14/s | 9.0× faster |
| Zsh | 75 ms | 13/s | 9.2× faster |
| Dash | 68 ms | 15/s | 8.3× faster |
| Ksh | 73 ms | 14/s | 9.0× faster |
| Brush | 94 ms | 11/s | 12× faster |
| Bash 5 | 83 ms | 12/s | 10× faster |
| Fish | 38 ms | 26/s | 4.7× faster |
| Nushell | 47 ms | 21/s | 5.7× faster |

### [SHA-256 of a file](bench/shell-results.json#L182)

| Shell | Time | Speed | Improvement |
|---|---:|---:|---:|
| **JBash** | **8.9 ms** | **113/s** | **Fastest** |
| Bash | 22 ms | 46/s | 2.5× faster |
| Zsh | 22 ms | 45/s | 2.5× faster |
| Dash | 19 ms | 52/s | 2.2× faster |
| Ksh | 20 ms | 51/s | 2.2× faster |
| Brush | 29 ms | 35/s | 3.2× faster |
| Bash 5 | 30 ms | 34/s | 3.3× faster |
| Fish | 24 ms | 41/s | 2.7× faster |
| Nushell | 30 ms | 33/s | 3.4× faster |

<details>
<summary><strong>Three more tasks, including the one Dash and Ksh win</strong></summary>

### [Count hits in 16 files with `grep | wc -l`](bench/shell-results.json#L82)

| Shell | Time | Speed | Improvement |
|---|---:|---:|---:|
| **JBash** | **9.4 ms** | **107/s** | **Fastest** |
| Bash | 84 ms | 12/s | 8.9× faster |
| Zsh | 84 ms | 12/s | 9.0× faster |
| Dash | 81 ms | 12/s | 8.7× faster |
| Ksh | 81 ms | 12/s | 8.6× faster |
| Brush | 107 ms | 9.4/s | 11× faster |
| Bash 5 | 94 ms | 11/s | 10× faster |
| Fish | 57 ms | 17/s | 6.1× faster |
| Nushell | 59 ms | 17/s | 6.3× faster |

### [Count hits in 16 files with `grep -cF`](bench/shell-results.json#L132)

| Shell | Time | Speed | Improvement |
|---|---:|---:|---:|
| **JBash** | **8.8 ms** | **114/s** | **Fastest** |
| Bash | 67 ms | 15/s | 7.6× faster |
| Zsh | 66 ms | 15/s | 7.6× faster |
| Dash | 57 ms | 17/s | 6.5× faster |
| Ksh | 64 ms | 16/s | 7.3× faster |
| Brush | 74 ms | 14/s | 8.4× faster |
| Bash 5 | 72 ms | 14/s | 8.3× faster |
| Fish | 46 ms | 22/s | 5.2× faster |
| Nushell | 52 ms | 19/s | 5.9× faster |

### [Print “ready”](bench/shell-results.json#L232)

| Shell | Time | Speed | Improvement |
|---|---:|---:|---:|
| **JBash** | **5.5 ms** | **180/s** | Not first |
| Bash | 6.3 ms | 158/s | 1.1× faster |
| Zsh | 7.0 ms | 142/s | 1.3× faster |
| Dash | 4.2 ms | 239/s | 1.3× slower |
| Ksh | 4.8 ms | 209/s | 1.2× slower |
| Brush | 11 ms | 91/s | 2.0× faster |
| Bash 5 | 14 ms | 69/s | 2.6× faster |
| Fish | 9.1 ms | 110/s | 1.6× faster |
| Nushell | 15 ms | 66/s | 2.8× faster |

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
