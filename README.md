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

To see up to 200 bytes from the start of each of the last five lines, run `LC_ALL=C jutils tail -5 log | LC_ALL=C jutils cut -c1-200`. Set the locale on both commands for byte positions. With matching binaries, JBash can keep the pipeline in the shell and still report both entries in `PIPESTATUS`. Use the UTF-8 locale for character positions.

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

**Where they win:** Dash starts faster and also answers trivial commands faster in an open session. For longer scripts, see the [loop and input comparison](#loops-functions-and-line-input). Bash is the safe choice for a script that must behave exactly like Bash.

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

### [Loops, functions and line input](bench/language-results.json)

JBash finished first in all 31 rounds of each of these three scripts. The next fastest was macOS Ksh. Each time is the median in milliseconds for a fresh process, including startup.

|Shell|20,000 loop rounds|5,000 function calls|Read 5,000 lines|
|---|---:|---:|---:|
|**JBash**|**4.30**|**3.93**|**4.16**|
|macOS Ksh|12.97|8.89|5.53|
|Ksh 93u+m 1.0.10|18.51|13.39|10.69|
|Nushell|14.08|13.52|11.59|
|Dash 0.5.13.6|32.17|16.46|10.67|
|macOS Dash|32.91|15.97|51.20|
|macOS Zsh|30.99|27.85|53.72|
|Zsh 5.9.3|31.78|28.81|54.24|
|macOS Bash|45.93|22.58|17.65|
|Bash 5.3.20|45.39|27.59|26.88|
|Brush|97.39|43.26|71.32|
|Fish|359.07|118.82|105.25|

Apple M3 Ultra, macOS 27.0.1, JBash `22fe479`. [Reproduce the comparison](bench/README.md#loops-function-calls-and-lines). Each shell used a fresh process and warm files. Fish and Nushell used their own syntax. The [older measurements](bench/shell-language.json) used a different build and system load. These results do not measure a change between releases.

### Previewing search results

Run `LC_ALL=C jutils batch rg -n 'entry|warning' log :: head -5` for the first five numbered hits. A matching JUtils build lets JBash handle this inside the shell. It still checks for binary data after the fifth hit.

With 30 fresh shells each running four searches on a cached 4 KiB file, median time fell from 46.887 to **12.106 ms**. Dash with macOS `grep -En -m 5` took 28.503 ms. On an 8 MiB file JBash took **18.399 ms**, down from 52.637 ms. For one shell doing one search of that larger file, Dash and grep finished sooner at 2.291 ms versus 2.488 ms for JBash. [Reproduce the 21 shuffled rounds](bench/README.md#first-five-search-hits).

### Last five search hits

Run `LC_ALL=C jutils batch rg -n 'entry|warning' log :: cut -c1-20 :: tail -5`. A matching JBash and JUtils can do this in the shell. They keep the last five matches in file order, check the whole file and return a nonzero status on a miss.

With 30 fresh shells running four searches each on a warm 4 MiB log, the group finished in **15.37 ms**, down from 60.50 ms. The new pair with `--no-fuse` took 36.12 ms. Dash with mawk took 70.72 ms. On a 4 KiB log the same workload took 15.91 ms, down from 49.98 ms. For just one 4 KiB search per shell, Dash with awk was faster at 11.71 ms versus 12.38 ms. [Reproduce the 13 shuffled rounds](bench/README.md#last-five-search-hits).

### Clip each hit before selecting five

Run `LC_ALL=C jutils batch rg -n 'entry|warning' log :: cut -c1-20 :: head -5`. With a matching JUtils, JBash keeps just the requested prefixes in the shell. The command now returns success for five real matches in an 8 MiB log where the previous build printed them and reported a miss.

With four searches per shell on a cached **4 MiB** log, median time fell from 29.98 to **3.74 ms** for one shell and from 61.27 to **15.15 ms** for 30. Dash with macOS awk took 10.38 and 29.36 ms. For a single search by one shell, awk finished in 2.48 ms and JBash in 2.59 ms. [Reproduce the 11 shuffled rounds](bench/README.md#clip-numbered-matches-before-head).

### Reusing a JUtils path

Scripts can set `u=~/.local/bin/jutils` and run `LC_ALL=C "$u" head -n 5 log` without launching another program for each supported read. JBash checks the executable each time.

Four previews of a cached 4 KiB file took **2.493 ms** in a fresh JBash, down from 9.145 ms at `5a1e215`. With 10 shells, the median from first launch to last exit fell from 11.949 to **4.100 ms**. With 30 it fell from 28.201 to **10.064 ms**. At 30, macOS Dash took 30.608 ms with the same JUtils command and 27.850 ms with macOS `head`.

At 30 clients on an 8 MiB file, the same four previews took **9.982 ms** down from 28.034 ms. Each read returns just the first five lines. Across one and four previews at both sizes, JBash improved in all 252 pairs against the earlier build. [Reproduce the 21 shuffled rounds](bench/README.md#jutils-path-in-a-variable) on an Apple M3 Ultra with macOS 27.0.1 and JUtils `931d639`.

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

### Explicit JUtils pipelines

On an 8 MiB file with four long lines, 30 JBash processes each ran `LC_ALL=C jutils tail -5 log | LC_ALL=C jutils cut -c1-20` four times. Median peak memory fell from **43.53 to 5.50 MiB per client**. The group finished in **40.57 ms**, down from 68.67 ms at `1d36747`. CPU time per client fell from 19.61 to 7.51 ms. The 4 KiB control showed no consistent change. [Reproduce the 31 paired rounds and compare other shells](bench/README.md#explicit-jutils-pipelines).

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
