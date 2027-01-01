# JBash benchmark results

[JBash](../README.md) · [Reproduce the tests](README.md) · [Earlier benchmarks](../docs/benchmarks.md)

## How it compares

**Time** is the median for the whole script, startup included. **Speed** is how often it finishes per second. The last column compares each shell with JBash.

### [Count lines in 16 files with `cat | wc -l`](shell-results.json#L39)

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

### [SHA-256 of a file](shell-results.json#L192)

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

### [Count hits in 16 files with `grep | wc -l`](shell-results.json#L90)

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

### [Count hits in 16 files with `grep -cF`](shell-results.json#L141)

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

### [Print “ready”](shell-results.json#L243)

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

[Apple M3 Ultra · macOS 27.0.1 · JBash 02b5b3c with JUtils 2cc38da · Bash 3.2.57 and 5.3.20 · Zsh 5.9 · Dash build 16 · Ksh 93u+ · Brush 0.5.0 · Fish 4.10.0 · Nu 0.118.0](shell-results.json)

[31 randomized rounds](shell-results.json) per task with a warm cache. Nushell uses its external-command syntax. Every run checked exact bytes, stderr and exit status. [Reproduce the comparison](README.md). Other work kept the Mac busy during this run (load average 58 on 32 cores at the start), so times are higher than on an idle Mac. All tools ran under the same conditions in shuffled order.

### [Loops, functions and line input](language-results.json)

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

Apple M3 Ultra, macOS 27.0.1, JBash `22fe479`. [Reproduce the comparison](README.md#loops-function-calls-and-lines). Each shell used a fresh process and warm files. Fish and Nushell used their own syntax. The [older measurements](shell-language.json) used a different build and system load. These results do not measure a change between releases.

### Loops that read from a pipe

`cat small | while read -r line; do ((n++)); done` with 20,000 lines (0.9 MB) on an Apple silicon Mac, 21 rounds in random order, whole process, with other work on the Mac. Since December 31, 2026 JBash reads such a pipe in blocks.

|Shell|Median ms|p95 ms|
|---|---:|---:|
|JBash|8.1|8.7|
|zsh|318.3|344.1|
|macOS Bash 3.2|327.4|362.6|
|GNU Bash 5.3|343.8|387.7|

### Previewing search results

Run `LC_ALL=C jutils batch rg -n 'entry|warning' log :: head -5` for the first five numbered hits. A matching JUtils build lets JBash handle this inside the shell. It still checks for binary data after the fifth hit.

With 30 fresh shells each running four searches on a cached 4 KiB file, median time fell from 46.887 to **12.106 ms**. Dash with macOS `grep -En -m 5` took 28.503 ms. On an 8 MiB file JBash took **18.399 ms**, down from 52.637 ms. For one shell doing one search of that larger file, Dash and grep finished sooner at 2.291 ms versus 2.488 ms for JBash. [Reproduce the 21 shuffled rounds](README.md#first-five-search-hits).

### Last five search hits

Run `LC_ALL=C jutils batch rg -n 'entry|warning' log :: cut -c1-20 :: tail -5`. A matching JBash and JUtils can do this in the shell. They keep the last five matches in file order, check the whole file and return a nonzero status on a miss.

With 30 fresh shells running four searches each on a warm 4 MiB log, the group finished in **15.37 ms**, down from 60.50 ms. The new pair with `--no-fuse` took 36.12 ms. Dash with mawk took 70.72 ms. On a 4 KiB log the same workload took 15.91 ms, down from 49.98 ms. For just one 4 KiB search per shell, Dash with awk was faster at 11.71 ms versus 12.38 ms. [Reproduce the 13 shuffled rounds](README.md#last-five-search-hits).

### Clip each hit before selecting five

Run `LC_ALL=C jutils batch rg -n 'entry|warning' log :: cut -c1-20 :: head -5`. With a matching JUtils, JBash keeps just the requested prefixes in the shell. The command now returns success for five real matches in an 8 MiB log where the previous build printed them and reported a miss.

With four searches per shell on a cached **4 MiB** log, median time fell from 29.98 to **3.74 ms** for one shell and from 61.27 to **15.15 ms** for 30. Dash with macOS awk took 10.38 and 29.36 ms. For a single search by one shell, awk finished in 2.48 ms and JBash in 2.59 ms. [Reproduce the 11 shuffled rounds](README.md#clip-numbered-matches-before-head).

### Reusing a JUtils path

Scripts can set `u=~/.local/bin/jutils` and run `LC_ALL=C "$u" head -n 5 log` without launching another program for each supported read. JBash checks the executable each time.

Four previews of a cached 4 KiB file took **2.493 ms** in a fresh JBash, down from 9.145 ms at `5a1e215`. With 10 shells, the median from first launch to last exit fell from 11.949 to **4.100 ms**. With 30 it fell from 28.201 to **10.064 ms**. At 30, macOS Dash took 30.608 ms with the same JUtils command and 27.850 ms with macOS `head`.

At 30 clients on an 8 MiB file, the same four previews took **9.982 ms** down from 28.034 ms. Each read returns just the first five lines. Across one and four previews at both sizes, JBash improved in all 252 pairs against the earlier build. [Reproduce the 21 shuffled rounds](README.md#jutils-path-in-a-variable) on an Apple M3 Ultra with macOS 27.0.1 and JUtils `931d639`.

### Previewing a large file

With 30 clients each running `tail -5 log | cut -c1-20` four times on an 8 MiB file with four long lines, median wall time fell from **44.50 to 36.42 ms**. Median peak RSS per client fell from **43.34 to 5.45 MiB**. One client went from 8.73 to 6.04 ms. Both improved in all 31 pairs. The 4 KiB control was a tie.

With ordinary 64-byte lines, four `jutils batch tail -5 log :: cut -c1-20` previews in one shell took **3.78 ms** instead of 13.89 ms. The same JUtils executable under macOS Dash took 16.40 ms. [How to reproduce both tests](../docs/guide.md#preview-benchmarks).

With 30 shells each running `cat log | head -5` four times on an 8 MiB log, the group finished in **68.07 ms**, down from 180.91 ms at `1fe6cdf`. Median peak memory per shell fell from 43.86 to 5.86 MiB. Dash took 87.50 ms and macOS Bash took 92.24 ms. JBash with `--no-fuse` took 66.32 ms.

One shell running the pipeline once took 5.78 ms, down from 7.54 ms. On 4 KiB files the change was between 1.3% faster and 4.1% slower across six cases. A 61-pair follow-up on the slowest small-file case measured 55.38 ms before and 55.42 ms after. For a new preview, `head -5 log` reads the file directly.

[Reproduce the comparison with the original launcher](https://github.com/JudeMurphy/JBash/blob/62eca04534aa864acc8ee337e5466ad3ca115fe8/bench/head.py) with `python3 bench/head.py /path/to/old/jbash target/release/jbash --seed 281226`, then repeat with seed `291226`. Use `--small-control --rounds 61 --seed 301226` for the follow-up. The main results are medians of 22 shuffled rounds per case on an M3 Ultra running macOS 27.0.1, using 1, 10 and 30 clients and cached synthetic files. Each timed batch starts fresh shells. Each shell runs one or four pipelines. The timer includes process launch and waits for the last shell to exit.

### Previewing frequent grep matches

When every line of a cached 8 MiB log matched `grep -n entry log | head -5 | cut -c1-20`, JBash used to collect the matches before starting the programs. It now hands off to real pipes as soon as a block reaches the 64 KiB output threshold.

- **1 shell** took 9.30 ms, down from 24.82 ms. Peak memory fell from 42.31 to 6.36 MiB.
- **10 shells** took 17.51 ms, down from 35.14 ms. Median peak per shell fell from 44.11 to 6.57 MiB.
- **30 shells** took 62.35 ms, down from 67.20 ms. Median peak per shell fell from 44.42 to 6.62 MiB.

Each shell ran the pipeline four times. One preview in one shell went from 7.77 to 4.00 ms. At 30 shells with four previews, `--no-fuse` took 63.62 ms, macOS Bash 83.44 ms and Dash 83.33 ms. There was no consistent gain on 4 KiB inputs or when only the first five lines matched. In the latter case the 30-shell median went from 19.10 to 19.13 ms.

[Run the benchmark](head.py) with `python3 bench/head.py /path/to/old/jbash target/release/jbash --grep dense --seed 529814` and seed `247195`. Use JBash `9f15e60` with JUtils `fad4e47` for the old build. For the sparse control use `--grep sparse --rounds 7 --seed 781556` and `--grep sparse --paired-only --rounds 45 --seed 512834`. Medians across 22 dense and 52 sparse randomized pairs, from launch to last exit, on an Apple M3 Ultra with macOS 27.0.1 in the C locale. Each invocation checks stdout, stderr and exit status.

### Explicit JUtils pipelines

On an 8 MiB file with four long lines, 30 JBash processes each ran `LC_ALL=C jutils tail -5 log | LC_ALL=C jutils cut -c1-20` four times. Median peak memory fell from **43.53 to 5.50 MiB per client**. The group finished in **40.57 ms**, down from 68.67 ms at `1d36747`. CPU time per client fell from 19.61 to 7.51 ms. The 4 KiB control showed no consistent change. [Reproduce the 31 paired rounds and compare other shells](README.md#explicit-jutils-pipelines).

### Trimming long log lines

Thirty JBash processes each ran `tail -5 log | cut -c1-200` four times on a cached 4 MiB file with four long lines. With the updated JUtils reader the group took **34.73 ms**, down from 272.31 ms with JBash `62eca04` and JUtils `17c1c11`. At 1 and 10 processes the times went from 7.45 to 4.65 ms and from 76.17 to 9.89 ms. On 4 KiB files there was no consistent gain. In five separate rounds at 30 processes the same 4 MiB task took 37.22 ms with JBash, 636.44 ms with Dash and 683.89 ms with macOS Bash.

[Reproduce the comparison](https://github.com/JudeMurphy/JUtils/blob/main/bench/columns.py) with `python3 ../JUtils/bench/columns.py /path/to/old/jbash target/release/jbash --seed 381402` and seed `481402`. These are medians of 22 shuffled pairs on an Apple M3 Ultra running macOS 27.0.1 in the C locale, from first launch to last exit. For the separate system comparison use `--native --rounds 5 --seed 517780`.

### Reading with the universal JUtils package

A shell that missed the universal JUtils package started a new process for every `jutils head -n 5 log`. With four previews per shell and the same package throughout, 30 shells finished in **11.29 ms instead of 37.55 ms** on a cached 4 KiB log. The group took 2.35 ms at one shell and 4.66 ms at ten, down from 9.47 and 13.18 ms. On an 8 MiB log at 30 shells, 36.17 ms fell to 10.93 ms. The single-architecture JUtils build was already recognized and showed no consistent change.

Run [the preview benchmark](head.py) with `python3 bench/head.py /path/to/old/jbash target/release/jbash --jutils ../JUtils/dist/jutils --seed 711257` and seed `811257`. Both JBash builds linked the same updated reader. The baseline used the dispatcher from `62eca04`. These medians cover 22 shuffled pairs on an Apple M3 Ultra with macOS 27.0.1 in the C locale. The benchmark uses `posix_spawn` for every shell and times the whole group from first launch to last exit.

### Searches with `rg` inside the shell

JBash now answers `rg` for files, folders and pipes itself. Median milliseconds until the last shell has finished, with the build just before this change → with it, next to macOS Dash with ripgrep.

| Script | 1 shell | 10 shells | 30 shells |
|---|---:|---:|---:|
| `rg -n import src \| head -5`, many hits | 16.9 → 9.3, Dash 23.6 | 21.0 → 12.6, Dash 33.1 | 61.0 → 31.6, Dash 126 |
| `rg -n import src \| cut -c1-200 \| head -40`, many hits | 17.8 → 8.4, Dash 25.2 | 49.1 → 23.6, Dash 74.0 | 131 → 66.5, Dash 170 |
| The same with few hits | 135 → 94.0, Dash 207 | 1,275 → 855, Dash 1,324 | 4,038 → 1,914, Dash 4,082 |
| The same in a small folder | 15.2 → 7.3, Dash 16.7 | 30.8 → 22.9, Dash 36.9 | 69.1 → 60.3, Dash 87.9 |

These are 31, 21 and 9 shuffled rounds on an Apple M3 Ultra with macOS 27.0.1. The first three rows search a private source folder, the last one the source of JUtils. For one file, `rg -n 'fn main' src/main.rs` took 2.4 ms with one shell, down from 5.7 ms. Dash took 4.8 ms and macOS Bash 7.0 ms.

A search also ends once `head` has its lines, as long as nothing in the script asks for its exit code. The table compares the build just before that change with the one after it, 19 or 20 shuffled pairs each.

| Script | 1 shell | 10 shells | 30 shells |
|---|---:|---:|---:|
| `rg -n TEXT DIR \| cut -c1-200 \| head -20`, 1,000 hits in 7,595 files | 28.9 → 6.7 | 176 → 32.2 | 537 → 85.7 |
| `rg -n TEXT DIR \| grep -v WORD \| head -30`, same files | 52.6 → 7.7 | 417 → 31.5 | 1,357 → 85.2 |
| The first script in 45 files | 6.8 → 6.8, tie | 29.1 → 30.0, tie | 86.8 → 85.3, tie |

Few real searches have that many hits. Over 539 searches from old agent sessions the mean gain was 5 to 6%.

### `grep -r` inside the shell

Common forms of `grep -r` run in the shell, too, and end once `head` has its lines. Median milliseconds until the last shell has finished, JBash `b32ec10` → `2063e91`. The first two rows search 45 files, the others 1,471 in a private checkout.

| Script | 1 shell | 10 shells | 30 shells |
|---|---:|---:|---:|
| `grep -rn 'fn ' DIR` | 6.8 → 4.5 | 10.9 → 8.8 | 40.6 → 34.5 |
| `grep -rnC2 unsafe DIR` | 7.4 → 5.0 | 11.2 → 9.4 | not measured |
| `grep -rn import DIR \| head -20` | 11.1 → 4.8 | 24.6 → 9.1 | 163 → 48.8 |
| `grep -rn --include=index.ts import DIR` | 8.0 → 5.2 | 16.7 → 14.8 | 61.8 → 56.8 |
| `grep -rn WORD DIR`, no hit | 28.7 → 26.3 | 142 → 143, tie | 651 → 636, tie |
| `grep -rn --include='*.ts' WORD DIR` | 25.0 → 22.1 | 119 → 121, tie | 351 → 351, tie |
| `grep -rnC2 WORD DIR` | tie | 147 → 150, tie | 668 → 723, slower |

These are 21, 15 and 9 shuffled rounds on December 31, 2026, and 25 for the tie of `--include='*.ts'` with 30 shells. That row depends on what else runs. Beside one endless ripgrep search 30 shells took 1,691 ms instead of 1,289, beside four 2,612 instead of 3,408. The slower row in the table lost 7 of 9 pairs.

### Git reads inside the shell

`git log`, `show` and `rev-parse` run in the shell in [common forms](../docs/guide.md#fuse-read-only-pipelines). `status --short` and `diff --stat` go to the matching `jutils` instead of Git. The table has median milliseconds in the JUtils checkout, with the build just before this change → with it, next to Dash.

| Script | 1 shell | 10 shells | 30 shells |
|---|---:|---:|---:|
| `git log --oneline -5` | 8.2 → 2.4, Dash 8.3 | 13.6 → 5.3, Dash 13.6 | 40.6 → 27.5, Dash 42.8 |
| Two `git rev-parse` in `$( )` | 12.3 → 2.3, Dash 14.6 | 20.0 → 4.6, Dash 22.4 | 41.0 → 16.9, Dash 49.9 |
| `git status --short` | 9.1 → 4.0, Dash 9.2 | 17.5 → 8.4, Dash 16.9 | 64.1 → 34.4, Dash 72.0 |
| `git diff --stat` | 7.5 → 3.8, Dash 7.5 | 13.3 → 7.7, Dash 12.6 | 34.2 → 30.2, Dash 34.1 |

These are 31, 15 and 11 shuffled rounds. The new build was ahead of the old one in every round but one.

`status -sb` and the usual forms of `git diff` need no Git either since `2063e91`. In a private checkout with 6,600 tracked files, 75 of them changed, `b32ec10` → `2063e91`:

| Script | 1 shell | 10 shells | 30 shells |
|---|---:|---:|---:|
| `git status -sb` | 54.9 → 20.0 | 227 → 116 | 689 → 314 |
| `git diff` | 65.3 → 22.7 | 174 → 119 | 485 → 355 |
| `git diff --check` | 43.6 → 15.6 | 155 → 105 | not measured |
| `git diff HEAD --stat` | 41.3 → 14.0 | 169 → 120 | not measured |
| `git diff --name-only` | 25.9 → 12.2 | 126 → 94.0 | 383 → 274 |
| `git diff -- FILE` | 13.9 → 5.1 | 36.1 → 26.4 | 58.0 → 20.6 |
| `git status --short` | 26.5 → 19.7 | 110 → 99.9 | 313 → 314, tie |
| `git diff --stat` | 19.8 → 17.8 | 126 → 115 | 315 → 324, tie |

These are 21, 15 and 9 shuffled rounds. `git grep` goes to the matching `jutils`, see [its table](https://github.com/JudeMurphy/JUtils/blob/main/bench/results.md#more-git-questions-without-git). When a script can ask for the exit code of `git diff` or `git grep` in a pipe, Git itself runs as before.

### Loops, `case` and `printf`

Median milliseconds with the build just before these changes → with them, startup included.

| Work in one shell | 1 shell | 10 shells | 30 shells |
|---|---:|---:|---:|
| 1,000 rounds of `case` with sets such as `[1-3]?` | 10.8 → 2.5 | 12.4 → 4.1 | 29.9 → 13.8 |
| 1,000 rounds with two trims such as `${p%[0-9]*}` | 11.1 → 5.8 | 12.7 → 7.3 | 29.7 → 20.6 |
| 1,000 replacements `${v//[0-9 ]/_}` | 8.1 → 4.7 | 9.6 → 6.3 | 23.8 → 17.5 |
| 1,000 matches with `[[ =~ ]]` | 6.0 → 4.1 | 7.7 → 5.6 | 19.4 → 15.5 |
| 1,000 rounds of `case` with `+([0-9])5` | 6.7 → 4.1 | 8.2 → 5.7 | 20.6 → 16.1 |
| 100 formatted `printf` lines into a file | 8.2 → 4.3 | 26.7 → 6.3 | 158 → 16.3 |
| One function call | 2.0 → 2.0, tie | 3.4 → 3.4, tie | 11.7 → 11.5, tie |
| `/bin/cat FILE \| /usr/bin/head -1` | 2.0 → 2.0, tie | 3.5 → 3.5, tie | 10.8 → 11.2, tie |

Each cell has 31 shuffled pairs on December 30, 2026. A second run with another order had the same wins and ties. No other shell ran in these tests.

A line that `read` takes from a pipe costs about 0.2 µs more since `2063e91`, because a signal that comes meanwhile is noticed at once. `seq 5000 | while read -r l` went from 25.5 to 26.6 ms, slower in 49 of 61 pairs. 100 rounds of `echo $i | while read -r a` take 10% fewer instructions and 200 calls such as `x=$(f $i)` 8% fewer, both ties in time.

A longer loop, `for i in {1..200000}; do x=${v//a/x}; done`, went from 364 to **22 ms** and from 66 to 20 MB of memory. zsh took 125 ms, macOS Bash 235 ms, Bash 5.3 253 ms and ksh 273 ms, all medians of 9 rounds with one shell. `mapfile` read 5,000 lines in 3.1 ms, down from 73 ms. Bash 5.3 took 8.5 ms.

### Turns for program starts, tried and removed

For a day at most twelve programs could start at the same moment on the whole Mac. The first runs with 30 shells had fewer long outliers. On a busy Mac nothing was left of that: scripts with eight background jobs or six programs in a row were faster with turns in 96 of 192 pairs. So JBash starts programs without waiting.

## Rust and Blood

We wrote no part of JBash in Blood. The largest Rust hotspot we found accounted for 3.6% of a run. Even removing its entire cost would give at most a 1.04× speedup. See the [JUtils kernel comparisons](https://github.com/JudeMurphy/JUtils/blob/main/bench/results.md#rust-and-blood) for the work we did test in Blood.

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

Each run measured the slowest shell. We compared 200 pairs at 1 and 8 shells and 300 pairs at 30. With one shared file, median time fell 39% alone and 21% at eight. At 30, p95 rose **42%** (95% bootstrap interval +30% to +52%). That ruled out the [experimental patch](rejected.patch).

Startup changes gained less than 5%. We avoided reading ahead across calls to `read` because another reader can move the file position or change the data. Delaying output can change when a script sees a write error or when another process sees the text.

Run `python3 bench/blood.py` with JBash and JUtils on your path, or pass a JBash executable as the first argument and `--jutils PATH`. The script generates its inputs from this checkout and synthetic files, and measures one binary at a time. It never applies the patch. We tested only on Apple silicon. We did not run on Intel.

## Limits
- Dash starts about 0.5 to 1 ms faster. macOS Bash and Ksh start about as fast as JBash: `-c 'x=1'` takes 4.60 ms in JBash, 4.73 in macOS Bash, 4.99 in Ksh and 3.28 in Dash, median of 200 rounds on a busy Mac. An empty C program takes 3.97 ms, so Dash, which macOS starts from its system cache, stays ahead in very short scripts. The tables above were measured before this start became faster. An open Dash session also answers trivial commands faster.
- Terminal output, `$(...)` in a word and unsupported pipelines can require external programs.
- JBash is not a full replacement for Bash. `select` does not work, and a `RETURN` trap set inside a function does not run. Namerefs, `disown`, `SECONDS=` and `RANDOM=` behave differently. Some failures return another exit code than in Bash, and error messages have other words. The [compatibility page](../docs/compatibility.md) has the details. Use Bash for scripts that need these.

JBash builds on [Brush](https://github.com/reubeno/brush) by Reuben Olinsky and contributors. The patched [core](../vendor/brush-core) and [parser](../vendor/brush-parser) retain their [MIT license](../vendor/brush-core/LICENSE).
