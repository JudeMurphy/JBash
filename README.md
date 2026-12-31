![JBash, a fast shell for macOS by Jude Murphy](docs/images/jbash.jpg)

**Run your shell scripts in a fraction of the time.**

A shell is the program that reads your commands and runs them. Bash is one of the best known, and AI coding agents use it constantly. JBash is a Bash-style shell for Mac that does much of the work itself, where Bash would start a new program for each small step.

[Try it](#try-it) · [Install](#install) · [What's different from Bash](docs/compatibility.md) · [All benchmarks](bench/results.md)

## Why use it?

- **Quick loops.** JBash beat 11 other shells in 93 of 93 test runs of the scripts below.
- **Familiar commands.** You write the Bash you already know.
- **Made for AI agents.** They run many short scripts, so small savings add up all day.

| Script | JBash | vs GNU Bash |
|---|---:|---:|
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

JBash doesn't replace Bash everywhere. `select` doesn't work, for example, and a few other features behave differently. Check the [differences](docs/compatibility.md) and keep Bash for scripts that need them.

## Install

You need a Mac, the Xcode Command Line Tools (`xcode-select --install`), [rustup](https://rustup.rs/) and Python 3.9 or newer.

```sh
dir="$HOME/.local/share/jude-tools/JUtils"
git clone https://github.com/JudeMurphy/JUtils.git "$dir"
sh "$dir/scripts/install-agent-tools.sh"
```

This [installer](https://github.com/JudeMurphy/JUtils/blob/main/scripts/install-agent-tools.sh) sets up JBash, JUtils and JTerm's job runner, plus the skills that teach Claude Code and Codex to use them. Your Mac's own Bash stays as it is. Already have them? [Update here](https://github.com/JudeMurphy/JUtils/blob/main/docs/agent-setup.md).

## The family

| Tool | What it does |
|---|---|
| **JBash** | Runs shell scripts with less waiting |
| [JUtils](https://github.com/JudeMurphy/JUtils) | Finds and reads things in files, fast |
| [JTerm](https://github.com/JudeMurphy/JTerm) | Runs your commands, many at a time |

[Guide](docs/guide.md) · [Agent skill](.agents/skills/jbash/SKILL.md) · Built on [Brush](https://github.com/reubeno/brush) by Reuben Olinsky and contributors
