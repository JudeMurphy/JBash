![JBash, a fast shell for macOS by Jude Murphy](https://raw.githubusercontent.com/JudeMurphy/JBash/main/docs/images/jbash.jpg)

**A Bash-style shell for macOS that does the work itself.** Other shells start a new program for every `cat`, `grep` and `wc`. JBash runs the common ones inside the shell.

In all four file tasks below, JBash beat **every one of the eight shells we tested**: up to **9.02× macOS Bash · 9.20× Zsh · 10.13× Bash 5 · 6.12× Fish · 6.33× Nushell**. Same output, checked byte for byte.

Counting lines across [16 files](bench/shell-results.json#L32) takes **8 ms** instead of **74 ms**.

## How it compares
JBash shows median time in ms including startup, and ratios show how many times as long the other shells took (below 1× means faster).

### [Count across 16 files](bench/shell-results.json#L32)

Count lines with `cat | wc -l`, hits with `grep | wc -l` or matches directly with `grep -cF`.

| Shell | Lines | Hits | Direct |
|---|---:|---:|---:|
| **JBash** | **8.2 ms** | **9.4 ms** | **8.8 ms** |
| Bash | 9.0× | 8.9× | 7.6× |
| Zsh | 9.2× | 9.0× | 7.6× |
| Dash | 8.3× | 8.7× | 6.5× |
| Ksh | 9.0× | 8.6× | 7.3× |
| Brush | 12× | 11× | 8.4× |
| Bash 5 | 10× | 10× | 8.3× |
| Fish | 4.7× | 6.1× | 5.2× |
| Nushell | 5.7× | 6.3× | 5.9× |

### [Hash and print](bench/shell-results.json#L182)

| Shell | SHA-256 | Print ready |
|---|---:|---:|
| **JBash** | **8.9 ms** | **5.5 ms** |
| Bash | 2.5× | 1.1× |
| Zsh | 2.5× | 1.3× |
| Dash | 2.2× | 0.8× |
| Ksh | 2.2× | 0.9× |
| Brush | 3.2× | 2.0× |
| Bash 5 | 3.3× | 2.6× |
| Fish | 2.7× | 1.6× |
| Nushell | 3.4× | 2.8× |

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
