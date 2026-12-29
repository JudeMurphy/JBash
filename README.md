![JBash, a fast shell for macOS by Jude Murphy](docs/images/jbash.jpg)

**A Bash-style shell for macOS that does the work itself.** Other shells start a new program for every `cat`, `grep` and `wc`. JBash runs the common ones inside the shell.

In all four file tasks below, JBash beat **every one of the eight shells we tested**. Same output, checked byte for byte.

Count the lines in [16 files](bench/shell-results.json#L39): **JBash 9.3 ms** · Fish 71 ms · Nushell 92 ms · macOS Bash 125 ms · Zsh 149 ms

## Why use JBash

- **You write Bash.** Pipelines, functions, arrays and here documents work as you know them. Some parts [still differ](#limits).
- **Fewer programs to start.** `cat file | wc -l` is counted inside the shell, and common file reads run through [JUtils](https://github.com/JudeMurphy/JUtils) in memory, also a `jutils batch` with several reads.
- **It is checked.** Every benchmark below compares output, errors and exit status.

## For AI agents

**[Set up all three tools on a new Mac](https://github.com/JudeMurphy/JUtils/blob/main/docs/agent-setup.md)**. The guide covers installation, JCore, Codex and Claude Code skills, project-scoped MCP and a check for warm searches.

When you know the reads up front, group them in one call. This prints the first two section headings and the line count of this README.

```sh
jbash -c 'LC_ALL=C jutils batch grep -nF "## " README.md :: head -n 2 ::: wc -l README.md'
```

`::` filters one result and `:::` starts the next read. With matching [JUtils](https://github.com/JudeMurphy/JUtils) and JBash builds, this batch can run inside the shell with macOS `COMMAND_MODE=unix2003` or unset. If a search misses or a stage needs the full CLI, JBash hands off the whole batch before printing anything.

When later steps need the same folder or variables, keep a private [`jbash --session`](docs/session.md) open for one task, project and permission scope. Scripts run in order and keep their shell state. A plan can run up to four independent jobs at once.

With [JCore installed](docs/session.md#in-process-jutils-reads), try these two separate requests from the JBash checkout.

```sh
jbash --session <<'JSON'
{"id":"title","reads":[["head","-n","1","README.md"]]}
{"id":"lines","reads":[["wc","-l","README.md"]]}
JSON
```

JBash can combine up to four compatible single-file reads already waiting on the pipe. It returns one reply per `id` in order. Check each reply for errors and each `results[].status` for success. Reads use the folder where the session started. If a script changes folders, return there before sending more reads.

With 100 agents on an [M4 MacBook Air](docs/benchmarks.md), sessions answered **25,534 commands per second**. Starting JBash each time reached 2,129.

Add these lines to `AGENTS.md` or `CLAUDE.md`.

```text
Use JBash for shell commands: jbash -c '...'
Group independent reads with jutils batch. Read again after an edit.
Use a private jbash --session when later steps need shell state.
Fall back to the project's shell when a script needs something JBash does not support.
```

There is a [skill](.agents/skills/jbash/SKILL.md) for Codex and Claude Code. If an agent only needs to read files, the [JUtils MCP server](https://github.com/JudeMurphy/JUtils/blob/main/docs/worker.md#codex-and-claude-code) gives it no shell at all.

## Why it beats the others

Speed is one half, measured [below](#how-it-compares). The other half is what an agent gets back. We checked Bash 3.2 and 5.3, Zsh, Dash, Ksh, Brush, Fish and Nushell in the versions named under the tables.

|You need|JBash|The others|
|---|---|---|
|**Small pipelines**|`cat`, `grep` and `wc` run inside the shell|They start a program for each part. Nushell has its own commands instead|
|**Several file reads**|A `jutils batch` runs inside the shell|A program start for each read|
|**A session for agents**|JSON in, JSON out: status, output, errors and folder for every command|Nushell has an MCP server, the others have nothing like it|
|**Jobs side by side**|Up to four, answers stay separate and in order|Bash has `&` and `wait`, but the output mixes. Nushell has `par-each`|
|**Your Bash scripts**|Bash syntax, with [known gaps](#limits)|Bash runs all of them. Fish and Nushell have their own language|

**Where they win:** Dash starts faster and also answers trivial commands faster in an open session. Loops that stay inside the shell are faster in [several of them](#where-other-shells-are-faster). Bash is the safe choice for a script that must behave exactly like Bash.

## How it compares

**Time** is the median for the whole script, startup included. **Speed** is how often it finishes per second. The last column compares each shell with JBash.

### [Count lines in 16 files with `cat | wc -l`](bench/shell-results.json#L39)

| Shell | Time (ms) | Speed (per s) | vs JBash |
|---|---:|---:|---:|
| **JBash** | **9.3** | **107** | **Fastest** |
| Bash | 125 | 8.0 | 13× slower |
| Zsh | 149 | 6.7 | 16× slower |
| Dash | 123 | 8.2 | 13× slower |
| Ksh | 170 | 5.9 | 18× slower |
| Brush | 172 | 5.8 | 18× slower |
| Bash 5 | 141 | 7.1 | 15× slower |
| Fish | 71 | 14 | 7.6× slower |
| Nushell | 92 | 11 | 9.9× slower |

### [SHA-256 of a file](bench/shell-results.json#L192)

| Shell | Time (ms) | Speed (per s) | vs JBash |
|---|---:|---:|---:|
| **JBash** | **6.9** | **145** | **Fastest** |
| Bash | 21 | 47 | 3.1× slower |
| Zsh | 25 | 41 | 3.6× slower |
| Dash | 21 | 47 | 3.1× slower |
| Ksh | 22 | 46 | 3.2× slower |
| Brush | 31 | 33 | 4.4× slower |
| Bash 5 | 33 | 31 | 4.7× slower |
| Fish | 26 | 38 | 3.8× slower |
| Nushell | 33 | 30 | 4.8× slower |

<details>
<summary><strong>Three more tasks, including the one JBash does not win</strong></summary>

### [Count hits in 16 files with `grep | wc -l`](bench/shell-results.json#L90)

| Shell | Time (ms) | Speed (per s) | vs JBash |
|---|---:|---:|---:|
| **JBash** | **7.6** | **131** | **Fastest** |
| Bash | 84 | 12 | 11× slower |
| Zsh | 90 | 11 | 12× slower |
| Dash | 84 | 12 | 11× slower |
| Ksh | 89 | 11 | 12× slower |
| Brush | 123 | 8.1 | 16× slower |
| Bash 5 | 107 | 9.4 | 14× slower |
| Fish | 62 | 16 | 8.1× slower |
| Nushell | 62 | 16 | 8.2× slower |

### [Count hits in 16 files with `grep -cF`](bench/shell-results.json#L141)

| Shell | Time (ms) | Speed (per s) | vs JBash |
|---|---:|---:|---:|
| **JBash** | **8.2** | **122** | **Fastest** |
| Bash | 88 | 11 | 11× slower |
| Zsh | 93 | 11 | 11× slower |
| Dash | 86 | 12 | 10× slower |
| Ksh | 90 | 11 | 11× slower |
| Brush | 112 | 8.9 | 14× slower |
| Bash 5 | 105 | 9.5 | 13× slower |
| Fish | 58 | 17 | 7.1× slower |
| Nushell | 64 | 16 | 7.8× slower |

### [Print “ready”](bench/shell-results.json#L243)

| Shell | Time (ms) | Speed (per s) | vs JBash |
|---|---:|---:|---:|
| **JBash** | **6.2** | **161** | Not first |
| Bash | 5.7 | 177 | 1.1× faster |
| Zsh | 8.8 | 113 | 1.4× slower |
| Dash | 5.0 | 200 | 1.2× faster |
| Ksh | 5.6 | 179 | 1.1× faster |
| Brush | 13 | 79 | 2.0× slower |
| Bash 5 | 17 | 59 | 2.7× slower |
| Fish | 11 | 95 | 1.7× slower |
| Nushell | 17 | 58 | 2.8× slower |

</details>

[Apple M3 Ultra · macOS 27.0.1 · JBash 02b5b3c with JUtils 2cc38da · Bash 3.2.57 and 5.3.20 · Zsh 5.9 · Dash build 16 · Ksh 93u+ · Brush 0.5.0 · Fish 4.10.0 · Nu 0.118.0](bench/shell-results.json)

[31 randomized rounds](bench/shell-results.json) per task with a warm cache. Nushell uses its external-command syntax. Every run checked exact bytes, stderr and exit status. [Reproduce the comparison](bench/README.md). Other work kept the Mac busy during this run (load average 58 on 32 cores at the start), so times are higher than on an idle Mac. All tools ran under the same conditions in shuffled order.

### Where other shells are faster

These scripts start no other program, so only the shell's own speed counts.

#### [20,000 rounds of a `while` loop](bench/shell-language.json#L814)

| Shell | Time (ms) | Speed (per s) | vs JBash |
|---|---:|---:|---:|
| **JBash** | **44** | **23** | Not first |
| Bash | 57 | 17 | 1.3× slower |
| Bash 5 | 52 | 19 | 1.2× slower |
| macOS Zsh | 40 | 25 | 1.1× faster |
| Zsh | 42 | 24 | tie |
| Dash | 37 | 27 | 1.2× faster |
| Ksh | 27 | 37 | 1.6× faster |
| Brush | 117 | 8.6 | 2.6× slower |
| Nushell | 22 | 45 | 2.0× faster |

#### [5,000 function calls](bench/shell-language.json#L1113)

| Shell | Time (ms) | Speed (per s) | vs JBash |
|---|---:|---:|---:|
| **JBash** | **27** | **38** | Not first |
| Bash | 31 | 32 | 1.2× slower |
| Bash 5 | 32 | 31 | 1.2× slower |
| macOS Zsh | 40 | 25 | 1.5× slower |
| Zsh | 42 | 24 | 1.6× slower |
| Dash | 21 | 47 | 1.2× faster |
| Ksh | 20 | 51 | 1.3× faster |
| Brush | 57 | 18 | 2.1× slower |
| Nushell | 21 | 47 | 1.2× faster |

#### [5,000 lines with `while read`](bench/shell-language.json#L2707)

| Shell | Time (ms) | Speed (per s) | vs JBash |
|---|---:|---:|---:|
| **JBash** | **38** | **27** | Not first |
| Bash | 26 | 38 | 1.4× faster |
| Bash 5 | 32 | 31 | 1.2× faster |
| macOS Zsh | 36 | 27 | tie |
| Zsh | 38 | 26 | tie |
| Dash | 13 | 76 | 2.9× faster |
| Ksh | 18 | 56 | 2.1× faster |
| Brush | 56 | 18 | 1.5× slower |

Same Mac, 31 shuffled rounds, load average 49 on 32 cores. Newest versions here: Zsh 5.9.3, Dash 0.5.13.6 and Ksh 93u+m 1.0.10. macOS Zsh is 5.9. Fish was not part of these three, and Nushell not of the last one.

### Previewing a large file

With 30 clients each running `tail -5 log | cut -c1-20` four times on an 8 MiB file with four long lines, median wall time fell from **44.50 to 36.42 ms**. Median peak RSS per client fell from **43.34 to 5.45 MiB**. One client went from 8.73 to 6.04 ms. Both improved in all 31 pairs. The 4 KiB control was a tie.

With ordinary 64-byte lines, four `jutils batch tail -5 log :: cut -c1-20` previews in one shell took **3.78 ms** instead of 13.89 ms. The same JUtils executable under macOS Dash took 16.40 ms. [How to reproduce both tests](docs/guide.md#preview-benchmarks).

With 30 shells each running `cat log | head -5` four times on an 8 MiB log, the group finished in **68.07 ms**, down from 180.91 ms at `1fe6cdf`. Median peak memory per shell fell from 43.86 to 5.86 MiB. Dash took 87.50 ms and macOS Bash took 92.24 ms. JBash with `--no-fuse` took 66.32 ms.

One shell running the pipeline once took 5.78 ms, down from 7.54 ms. On 4 KiB files the change was between 1.3% faster and 4.1% slower across six cases. A 61-pair follow-up on the slowest small-file case measured 55.38 ms before and 55.42 ms after. For a new preview, `head -5 log` reads the file directly.

[Reproduce the comparison with the original launcher](https://github.com/JudeMurphy/JBash/blob/62eca04534aa864acc8ee337e5466ad3ca115fe8/bench/head.py) with `python3 bench/head.py /path/to/old/jbash target/release/jbash --seed 281226`, then repeat with seed `291226`. Use `--small-control --rounds 61 --seed 301226` for the follow-up. The main results are medians of 22 shuffled rounds per case on an M3 Ultra running macOS 27.0.1, using 1, 10 and 30 clients and cached synthetic files. Each timed batch starts fresh shells. Each shell runs one or four pipelines. The timer includes process launch and waits for the last shell to exit.

### Previewing frequent grep matches

When every line of a cached 8 MiB log matched `grep -n entry log | head -5 | cut -c1-20`, JBash used to collect the matches before starting the programs. It now hands off to real pipes as soon as a block reaches the 64 KiB output threshold.

- **1 shell** took 9.30 ms, down from 24.82 ms. Peak memory fell from 42.31 to 6.36 MiB.
- **10 shells** took 17.51 ms, down from 35.14 ms. Median peak per shell fell from 44.11 to 6.57 MiB.
- **30 shells** took 62.35 ms, down from 67.20 ms. Median peak per shell fell from 44.42 to 6.62 MiB.

Each shell ran the pipeline four times. One preview in one shell went from 7.77 to 4.00 ms. At 30 shells with four previews, `--no-fuse` took 63.62 ms, macOS Bash 83.44 ms and Dash 83.33 ms. There was no consistent gain on 4 KiB inputs or when only the first five lines matched. In the latter case the 30-shell median went from 19.10 to 19.13 ms.

[Run the benchmark](bench/head.py) with `python3 bench/head.py /path/to/old/jbash target/release/jbash --grep dense --seed 529814` and seed `247195`. Use JBash `9f15e60` with JUtils `fad4e47` for the old build. For the sparse control use `--grep sparse --rounds 7 --seed 781556` and `--grep sparse --paired-only --rounds 45 --seed 512834`. Medians across 22 dense and 52 sparse randomized pairs, from launch to last exit, on an Apple M3 Ultra with macOS 27.0.1 in the C locale. Each invocation checks stdout, stderr and exit status.

### Trimming long log lines

Thirty JBash processes each ran `tail -5 log | cut -c1-200` four times on a cached 4 MiB file with four long lines. With the updated JUtils reader the group took **34.73 ms**, down from 272.31 ms with JBash `62eca04` and JUtils `17c1c11`. At 1 and 10 processes the times went from 7.45 to 4.65 ms and from 76.17 to 9.89 ms. On 4 KiB files there was no consistent gain. In five separate rounds at 30 processes the same 4 MiB task took 37.22 ms with JBash, 636.44 ms with Dash and 683.89 ms with macOS Bash.

[Reproduce the comparison](https://github.com/JudeMurphy/JUtils/blob/main/bench/columns.py) with `python3 ../JUtils/bench/columns.py /path/to/old/jbash target/release/jbash --seed 381402` and seed `481402`. These are medians of 22 shuffled pairs on an Apple M3 Ultra running macOS 27.0.1 in the C locale, from first launch to last exit. For the separate system comparison use `--native --rounds 5 --seed 517780`.

### Reading with the universal JUtils package

A shell that missed the universal JUtils package started a new process for every `jutils head -n 5 log`. With four previews per shell and the same package throughout, 30 shells finished in **11.29 ms instead of 37.55 ms** on a cached 4 KiB log. The group took 2.35 ms at one shell and 4.66 ms at ten, down from 9.47 and 13.18 ms. On an 8 MiB log at 30 shells, 36.17 ms fell to 10.93 ms. The single-architecture JUtils build was already recognized and showed no consistent change.

Run [the preview benchmark](bench/head.py) with `python3 bench/head.py /path/to/old/jbash target/release/jbash --jutils ../JUtils/dist/jutils --seed 711257` and seed `811257`. Both JBash builds linked the same updated reader. The baseline used the dispatcher from `62eca04`. These medians cover 22 shuffled pairs on an Apple M3 Ultra with macOS 27.0.1 in the C locale. The benchmark uses `posix_spawn` for every shell and times the whole group from first launch to last exit.

## Rust and Blood

We wrote no part of JBash in Blood. The largest Rust hotspot we found accounted for 3.6% of a run. Even removing its entire cost would give at most a 1.04× speedup. See the [JUtils kernel comparisons](https://github.com/JudeMurphy/JUtils#rust-and-blood) for the work we did test in Blood.

**Baseline, 27 December 2026.** Apple M3 Ultra, 32 cores, 512 GiB, macOS 27.0.1, rustc 1.100.0. JBash `b778667` with JUtils `35c6b6cf`. The optimized JBash executable with debug symbols was 10,609,560 bytes. Times are per shell across 60 runs. CPU is median CPU time and memory is peak resident memory.

|Task|Median ms|p95 ms|CPU ms|MiB|
|---|---:|---:|---:|---:|
|Start|2.52|2.89|1.89|2.92|
|Search, read, edit, check a test log and read Git|19.18|23.95|19.29|7.72|
|Same work, 30 shells at once|51.08|64.26|26.18|7.77|

**A Rust change we rejected.** We cached the file type and borrowed compiled regular expressions. Each shell read 3,000 paths, matched them with `case` and printed the file names. Shells read either one shared file or separate copies. We fixed the plan and acceptance limits before the run and kept every result.

|Input|Shells|Median ms, before → after|p95 ms, before → after|
|---|---:|---:|---:|
|Shared|1|56 → 34|78 → 47|
|Shared|8|115 → 91|167 → 139|
|Shared|30|400 → 347|449 → 638|
|Private|1|56 → 35|89 → 59|
|Private|8|86 → 68|129 → 108|
|Private|30|275 → 276|339 → 310|

Each run measured the slowest shell. We compared 200 pairs at 1 and 8 shells and 300 pairs at 30. With one shared file, median time fell 39% alone and 21% at eight. At 30, p95 rose **42%** (95% bootstrap interval +30% to +52%). That ruled out the [experimental patch](bench/rejected.patch).

Startup changes gained less than 5%. We avoided reading ahead across calls to `read` because another reader can move the file position or change the data. Delaying output can change when a script sees a write error or when another process sees the text.

Run `python3 bench/blood.py` with JBash and JUtils on your path, or pass a JBash executable as the first argument and `--jutils PATH`. The script generates its inputs from this checkout and synthetic files, and measures one binary at a time. It never applies the patch. We tested only on Apple silicon. We did not run on Intel.

## Install

Follow the [combined setup guide](https://github.com/JudeMurphy/JUtils/blob/main/docs/agent-setup.md) for agent work. Then verify that a private `jbash --session` can read files through JCore without an explicit library path.

```sh
python3 -I "$HOME/.local/share/jude-tools/JUtils/scripts/check-agent-tools.py"
```

### Install the standalone CLI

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
- Dash starts about 1 ms faster. macOS Bash and Ksh start about as fast as JBash: `-c 'x=1'` takes 4.60 ms in JBash, 4.73 in macOS Bash, 4.99 in Ksh and 3.28 in Dash, median of 200 rounds on a busy Mac. An empty C program takes 3.97 ms, so Dash, which macOS starts from its system cache, stays ahead in very short scripts. The tables above were measured before this start became faster. An open Dash session also answers trivial commands faster.
- Terminal output, `$(...)` in a word and unsupported pipelines can require external programs.
- JBash is not a full replacement for Bash. `select` does not work, and a `RETURN` trap set inside a function does not run. Namerefs, `disown`, `SECONDS=` and `RANDOM=` behave differently. Some failures return another exit code than in Bash, and error messages have other words. The [compatibility page](docs/compatibility.md) has the details. Use Bash for scripts that need these.

JBash builds on [Brush](https://github.com/reubeno/brush) by Reuben Olinsky and contributors. The patched [core](vendor/brush-core) and [parser](vendor/brush-parser) retain their [MIT license](vendor/brush-core/LICENSE).

[Shell guide](docs/guide.md) · [Earlier benchmarks](docs/benchmarks.md) · [Verification](docs/guide.md#verify)
