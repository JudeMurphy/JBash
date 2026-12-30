![JBash, a fast shell for macOS by Jude Murphy](docs/images/jbash.jpg)

**Fastest of 12 shells across three scripts.** JBash won 93 of 93 runs, including startup.

| Script | JBash | vs GNU Bash |
|---|---:|---:|
| 20,000 iterations | 4.30 ms | **10.5×** |
| 5,000 calls | 3.93 ms | **7.0×** |
| Read 5,000 lines | 4.16 ms | **6.5×** |

[All 12 shells · M3 Ultra · Bash 5.3.20 · 31 rounds per script](bench/results.md#loops-functions-and-line-input)

[30 shells running four searches each](bench/README.md#four-searches-per-shell) finished in **26.71 ms** with JBash and JUtils, down from 96.89 ms on the previous pair. That’s **3.6× faster** on an 8 MiB log.

## Install

macOS · Apple Silicon or Intel · Xcode Command Line Tools · [rustup](https://rustup.rs/) · Python 3.9+

```sh
dir="$HOME/.local/share/jude-tools/JUtils"
git clone https://github.com/JudeMurphy/JUtils.git "$dir" &&
  sh "$dir/scripts/install-agent-tools.sh"
```

The [installer](https://github.com/JudeMurphy/JUtils/blob/main/scripts/install-agent-tools.sh) builds JBash, JUtils and JTerm’s headless tools and links the [JBash skill](.agents/skills/jbash/SKILL.md) for Codex and Claude Code.

[Updates](https://github.com/JudeMurphy/JUtils/blob/main/docs/agent-setup.md) · [Shell only](docs/guide.md#quick-start)

## For AI agents

JBash runs common pipelines in the shell. For [searches without line numbers](bench/README.md#unnumbered-searches), JBash can return the first five matches and report a miss without launching JUtils. On an M3 Ultra, four searches of a warm 8 MiB file in one shell fell from 14.23 to **4.36 ms**. Clipping each hit to 20 bytes took **4.62 ms** down from 43.89 ms. Reuse a private [session](docs/session.md) to keep variables and the working directory.

For read-only file access, connect the JUtils MCP server. Use [Codex project settings](https://github.com/JudeMurphy/JUtils/blob/main/docs/worker.md#codex-and-claude-code) or run this in the approved project for Claude Code.

```sh
claude mcp add --transport stdio --scope local jutils -- \
  "$HOME/.local/bin/jutils-agent" --mcp --root "$(pwd -P)"
```

Use Bash for `select`, function-local `RETURN` traps and [other Bash-specific behavior](docs/compatibility.md).

[All benchmarks](bench/results.md) · [Shell guide](docs/guide.md) · [Brush credits](bench/results.md#limits)
