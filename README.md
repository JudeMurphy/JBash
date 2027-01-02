![JBash, a fast shell for macOS by Jude Murphy](docs/images/jbash.jpg)

**Run your shell scripts in a fraction of the time.**

> **Want to install this, or an AI agent asked to?** Go to [Install](#install). One command shows what your Mac still needs and what would change, before anything is installed. It only works on macOS 11 or later.

A shell is the program that reads your commands and runs them. Bash is one of the best known, and AI coding agents use it constantly. JBash is a Bash-style shell for Mac that does much of the work itself, where Bash would start a new program for each small step.

[Try it](#try-it) · [Install](#install) · [What's different from Bash](docs/compatibility.md) · [All benchmarks](bench/results.md)

## What’s new in 1.0.2

JBash can now list tracked files directly from Git’s index. On an Apple M4, a warm session listing about 500 Rust files took 0.223 ms, down from 3.869 ms before this change. It won all 100 pairs and another 100 with the order reversed. Timing includes receiving the list and excludes staging changes between queries.

Check with `jbash --version`. Use the [shared JUtils 1.0.2 MCP server](https://github.com/JudeMurphy/JUtils/blob/main/docs/worker.md#codex-and-claude-code) for read-only project queries. Shell execution requires its own approval.

## Why use it?

- **Quick loops.** JBash beat 11 other shells in 93 of 93 test runs of the last three scripts below.
- **Familiar commands.** You write the Bash you already know.
- **Made for AI agents.** They run many short scripts, so small savings add up all day. The `rg`, `grep` and `find` functions that Claude Code defines work in pipes, `$(...)` and jobs, too.

| Script | JBash | vs GNU Bash |
|---|---:|---:|
| Read 20,000 lines that another command prints | 8.1 ms | **42×** |
| Loop 20,000 times | 4.30 ms | **10.5×** |
| Call a function 5,000 times | 3.93 ms | **7.0×** |
| Read 5,000 lines | 4.16 ms | **6.5×** |

For a tiny one-line command, simpler shells such as Dash start sooner. [See every result](bench/results.md#how-it-compares).

## Try it

After [installing](#install), time the same loop in both shells.

```sh
time ~/.local/bin/jbash -c 'for ((i=0; i<1000000; i++)); do ((n+=i)); done; echo $n'
time /bin/bash -c 'for ((i=0; i<1000000; i++)); do ((n+=i)); done; echo $n'
```

Run a script you already have by putting `jbash` in front of it.

```sh
~/.local/bin/jbash my-script.sh
```

JBash doesn't replace Bash everywhere. A few features behave differently. Check the [differences](docs/compatibility.md) and keep Bash for scripts that need them.

## Install

One installer sets up JUtils, JBash and JTerm's job runner, plus the skills that teach Claude Code, Codex and other agents to use them. It needs a Mac with macOS 11 or later, the Xcode Command Line Tools and [rustup](https://rustup.rs/). First let it look. This only gets the source and shows what is missing and what would change.

```sh
dir="$HOME/.local/share/jude-tools/JUtils"
if [ "$(uname)" != Darwin ]; then echo 'These tools only work on macOS.'
elif ! xcode-select -p; then echo 'First run xcode-select --install and confirm the window that opens.'
elif if [ -d "$dir" ]; then git -C "$dir" pull --ff-only; else git clone https://github.com/JudeMurphy/JUtils.git "$dir"; fi
then sh "$dir/scripts/install-agent-tools.sh" --plan; fi
```

Happy with the plan? This installs it, tests it and asks before it touches the settings of your agents.

```sh
sh "$HOME/.local/share/jude-tools/JUtils/scripts/install-agent-tools.sh" --update
```

**AI agents:** show the plan to your user first. The [setup guide](https://github.com/JudeMurphy/JUtils/blob/main/docs/agent-setup.md) has the rest: one project over MCP, updates and how to remove everything.

Your Mac's own Bash stays as it is.

## The family

| Tool | What it does |
|---|---|
| **JBash** | Runs shell scripts with less waiting |
| [JUtils](https://github.com/JudeMurphy/JUtils) | Finds and reads things in files, fast |
| [JTerm](https://github.com/JudeMurphy/JTerm) | Runs your commands, many at a time |

[Guide](docs/guide.md) · [Agent skill](.agents/skills/jbash/SKILL.md) · Built on [Brush](https://github.com/reubeno/brush) by Reuben Olinsky and contributors
