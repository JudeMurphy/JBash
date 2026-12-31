![JBash, a fast shell for macOS by Jude Murphy](docs/images/jbash.jpg)

**Four searches in one shell, [43.89 ms → 4.62 ms](bench/README.md#unnumbered-searches).** JBash is a Bash-style shell for macOS. It runs common [JUtils](https://github.com/JudeMurphy/JUtils) searches and filters inside the shell, so a loop can move from file to file without starting new processes.

[Install](#install) · [Agent skill](.agents/skills/jbash/SKILL.md) · [Compatibility](docs/compatibility.md) · [Benchmarks](#benchmarks)

## For AI agents

From the JBash checkout, preview up to five lines containing `fn ` or `struct ` per file.

```sh
~/.local/bin/jbash -c '
  u=~/.local/bin/jutils
  for file in src/main.rs src/cli.rs; do
    printf "%s\n" "$file"
    LC_ALL=C "$u" batch rg "fn |struct " "$file" :: head -5 || exit $?
  done
'
```

This loop stops on a miss and returns `1`. If a pipeline can’t run inside the shell, JBash starts the ordinary commands. Use `--no-fuse` to compare both paths.

| Task | Use |
|---|---|
| One command or loop | `jbash -c` |
| The same variables and working directory across calls | A private [`jbash --session`](docs/session.md) for one task, project and permission scope |
| Independent jobs with separate exit codes | [JTerm’s job runner](https://github.com/JudeMurphy/JTerm#for-ai-agents) |
| Read-only file access | [JUtils MCP for Codex and Claude Code](https://github.com/JudeMurphy/JUtils/blob/main/docs/worker.md#codex-and-claude-code) |

Keep the project’s required interpreter. Use Bash for `select`, function-local `RETURN` traps and [other Bash-specific behavior](docs/compatibility.md).

## Benchmarks

Each agent launched one shell and searched a warm 8 MiB log four times. Each search returned the first five matches, clipped to 20 bytes. For one agent, CPU time fell from **41.50 to 3.97 ms**.

| Agents | Previous pair | In-shell search |
|---:|---:|---:|
| 1 | 43.89 ms | **4.62 ms** |
| 10 | 52.12 ms | **7.43 ms** |
| 30 | 90.64 ms | **19.15 ms** |

[17 randomized pairs on an M3 Ultra](bench/README.md#unnumbered-searches), measured from startup until the last shell finished. The baseline used JBash `4fa1133` and JUtils `5dbd3e6`. In a separate [numbered search test](bench/README.md#four-searches-per-shell), 30 shells finished in **26.71 ms**, down from 96.89 ms.

### Shell scripts

JBash finished first in [93 of 93 runs across 12 shells](bench/results.md#loops-functions-and-line-input). Each median includes startup. The comparison uses GNU Bash 5.3.20.

| Script | JBash | vs GNU Bash |
|---|---:|---:|
| 20,000 iterations | 4.30 ms | **10.5×** |
| 5,000 calls | 3.93 ms | **7.0×** |
| Read 5,000 lines | 4.16 ms | **6.5×** |

More runs cover [`rg`](bench/results.md#searches-with-rg-inside-the-shell), [`grep -r`](bench/results.md#grep--r-inside-the-shell), [Git reads](bench/results.md#git-reads-inside-the-shell) and [loops with `case` and `printf`](bench/results.md#loops-case-and-printf) inside the shell.

## Install

macOS · Apple Silicon or Intel · Xcode Command Line Tools · [rustup](https://rustup.rs/) · Python 3.9+

Already installed? [Check or update the existing tools](https://github.com/JudeMurphy/JUtils/blob/main/docs/agent-setup.md). [Shell only](docs/guide.md#quick-start)

On a fresh Mac, clone JUtils and review the [installer](https://github.com/JudeMurphy/JUtils/blob/main/scripts/install-agent-tools.sh).

```sh
dir="$HOME/.local/share/jude-tools/JUtils"
git clone https://github.com/JudeMurphy/JUtils.git "$dir"
```

Run the reviewed installer as your own user. It builds JBash, JUtils and JTerm’s headless tools and links their skills for Codex and Claude Code.

```sh
sh "$HOME/.local/share/jude-tools/JUtils/scripts/install-agent-tools.sh" &&
  python3 -I "$HOME/.local/share/jude-tools/JUtils/scripts/check-agent-tools.py"
```

[All benchmarks](bench/results.md) · [Shell guide](docs/guide.md) · [Brush credits](bench/results.md#limits)
