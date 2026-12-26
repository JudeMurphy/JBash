![JBash, a fast shell for macOS by Jude Murphy](https://raw.githubusercontent.com/JudeMurphy/JBash/main/docs/images/jbash.jpg)

**A Bash-style shell for macOS that does the work itself.** Other shells start a new program for every `cat`, `grep` and `wc`. JBash runs the common ones inside the shell.

In all four file tasks below, JBash beat **every one of the eight shells we tested**: up to **9.02× macOS Bash · 9.20× Zsh · 10.13× Bash 5 · 6.12× Fish · 6.33× Nushell**. Same output, checked byte for byte.

Counting lines across [16 files](bench/shell-results.json#L32) takes **8 ms** instead of **74 ms**.

## How it compares

Median milliseconds including shell startup. Ratios show each shell’s time divided by JBash’s time. Below 1× the other shell won.

| Shell | [Line counts](bench/shell-results.json#L32) | [Matches via pipe](bench/shell-results.json#L82) | [Direct grep counts](bench/shell-results.json#L132) | [SHA-256](bench/shell-results.json#L182) | [Print “ready”](bench/shell-results.json#L232) |
|---|---:|---:|---:|---:|---:|
| **JBash** | **8.16** | **9.37** | **8.77** | **8.89** | 5.54 |
| macOS Bash | 73.56 · 9.02× | 83.82 · 8.94× | 66.96 · 7.63× | 21.88 · 2.46× | 6.34 · 1.14× |
| Zsh | 75.04 · 9.20× | 84.20 · 8.98× | 66.33 · 7.56× | 22.02 · 2.48× | 7.02 · 1.27× |
| Dash | 68.01 · 8.34× | 81.35 · 8.68× | 57.45 · 6.55× | 19.26 · 2.17× | **4.19** · 0.76× |
| Ksh | 73.44 · 9.00× | 80.79 · 8.62× | 63.69 · 7.26× | 19.68 · 2.21× | 4.79 · 0.87× |
| Brush | 94.20 · 11.55× | 106.78 · 11.39× | 73.95 · 8.43× | 28.79 · 3.24× | 10.93 · 1.97× |
| Homebrew Bash | 82.59 · 10.13× | 93.56 · 9.98× | 72.46 · 8.26× | 29.75 · 3.35× | 14.44 · 2.61× |
| Fish | 38.42 · 4.71× | 57.36 · 6.12× | 45.83 · 5.23× | 24.25 · 2.73× | 9.06 · 1.64× |
| Nushell | 46.85 · 5.74× | 59.34 · 6.33× | 51.56 · 5.88× | 30.25 · 3.40× | 15.24 · 2.75× |

[Apple M3 Ultra · macOS 27.0.1 · JBash 5764784 · Bash 3.2.57 and 5.3.20 · Zsh 5.9 · Dash build 16 · Ksh 93u+ · Brush 0.5.0 · Fish 4.10.0 · Nu 0.118.0](bench/shell-results.json)

[31 randomized rounds](bench/shell-results.json) per task with a warm cache. Each count script visits [16 files](bench/shell-results.json#L32). Nushell uses its external-command syntax. Every run checked exact bytes, stderr and exit status. [Reproduce the comparison](bench/README.md).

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

- [Dash and Ksh printed “ready” faster](bench/shell-results.json#L232).
- Terminal output, redirections and unsupported pipelines can require external programs.
- Bash compatibility is incomplete. Check the [compatibility matrix](docs/compatibility.md) before switching scripts.

JBash builds on [Brush](https://github.com/reubeno/brush) by Reuben Olinsky and contributors. The [patched core](vendor/brush-core) retains its [MIT license](vendor/brush-core/LICENSE).

[Shell guide](docs/guide.md) · [Earlier benchmarks](docs/benchmarks.md) · [Verification](docs/guide.md#verify)
