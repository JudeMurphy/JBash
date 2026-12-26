![JBash, a fast shell for macOS by Jude Murphy](https://raw.githubusercontent.com/JudeMurphy/JBash/main/docs/images/jbash.jpg)

**A Bash-style shell for macOS that does the work itself.** Other shells start a new program for every `cat`, `grep` and `wc`. JBash runs the common ones inside the shell.

In all four file tasks below, JBash beat **every one of the eight shells we tested**. Same output, checked byte for byte.

Count the lines in [16 files](bench/shell-results.json#L32): **JBash 8.2 ms** · Fish 38 ms · Nushell 47 ms · macOS Bash 74 ms · Zsh 75 ms

## How it compares
Every number is the median time for the whole script, startup included. Lower is better, bold is the lowest.

### [Count across 16 files](bench/shell-results.json#L32)

Count lines with `cat | wc -l`, hits with `grep | wc -l` or matches directly with `grep -cF`.

| Shell | Count lines | Count hits | Count directly |
|---|---:|---:|---:|
| **JBash** | **8.2 ms** | **9.4 ms** | **8.8 ms** |
| Bash | 74 ms | 84 ms | 67 ms |
| Zsh | 75 ms | 84 ms | 66 ms |
| Dash | 68 ms | 81 ms | 57 ms |
| Ksh | 73 ms | 81 ms | 64 ms |
| Brush | 94 ms | 107 ms | 74 ms |
| Bash 5 | 83 ms | 94 ms | 72 ms |
| Fish | 38 ms | 57 ms | 46 ms |
| Nushell | 47 ms | 59 ms | 52 ms |

### [Hash and print](bench/shell-results.json#L182)

| Shell | SHA-256 of a file | Print “ready” |
|---|---:|---:|
| **JBash** | **8.9 ms** | 5.5 ms |
| Bash | 22 ms | 6.3 ms |
| Zsh | 22 ms | 7.0 ms |
| Dash | 19 ms | **4.2 ms** |
| Ksh | 20 ms | 4.8 ms |
| Brush | 29 ms | 11 ms |
| Bash 5 | 30 ms | 14 ms |
| Fish | 24 ms | 9.1 ms |
| Nushell | 30 ms | 15 ms |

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
