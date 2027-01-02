# JBash guide

Run commands from the repository root unless a section says otherwise.

## JBash 1.0.2

From the repository root, run `git ls-files '*.rs'` in JBash. Quote the pattern so Git sees it even when files match in the current directory. Use `-z` for NUL-delimited paths. JBash delegates unsupported index formats and path patterns to Git.

Use a literal format and pass paths as arguments. For example, `for file in "$@"; do printf 'git add -- %q\n' "$file"; done` prints one command per path without executing it. For a NUL-delimited stream use `printf '%s\0' "$file"`. A bare NUL separator takes the compiled path only for direct output. Octal escapes and NUL assignments through `printf -v` use the general builtin. Check against `--no-fuse` when comparing behavior.

## Quick start

On a new Mac, follow the [agent setup guide](https://github.com/JudeMurphy/JUtils/blob/main/docs/agent-setup.md) to install the matching tools and verify JCore, skills and MCP.

The release targets macOS 11 or newer. Install the Xcode Command Line Tools and rustup. [Rust 1.100.0](../rust-toolchain.toml) is pinned. Both architectures built and passed signature checks. Runtime tests used an M4 on macOS 26.6.2. Intel, earlier macOS versions and other Apple Silicon chips remain untested.

Keep [JUtils](https://github.com/JudeMurphy/JUtils) beside JBash for Cargo to build the shared `JUtils/reads` library. The resulting executable runs without that checkout. A build with `MACOSX_DEPLOYMENT_TARGET=12.0` in front starts a little faster on Apple silicon, but does not run on macOS 11.

```sh
git clone https://github.com/JudeMurphy/JUtils.git
git clone https://github.com/JudeMurphy/JBash.git
cd JBash
cargo build --release --locked
target/release/jbash --version

# To build a single binary for both architectures
rustup target add aarch64-apple-darwin x86_64-apple-darwin
./scripts/release.sh
file target/universal/jbash
```

The release script signs the shell with Apple's hardening entitlement `com.apple.security.hardened-process.dyld-ro`. The loader's memory is then read-only, and on macOS 27 a short command takes about 6% less time. A background job takes more: a script with eight of them ran about 5% longer when 10 or 30 such shells worked at once. Older systems ignore the entitlement. A plain Cargo build does not have it.

Extract filenames from an array, then pass a command through standard input.

```sh
target/release/jbash -c 'files=(src/main.rs src/cli.rs); printf "%s\n" "${files[@]##*/}"'
# main.rs
# cli.rs

printf '%s\n' 'echo "$1"' | target/release/jbash -s -- hello
# hello
```

Run a trusted script with `target/release/jbash path/to/script.sh arg1 arg2`. Use `-n` to check syntax without executing the script. Scripts launched directly still use the interpreter named in their shebang. You can also [link JBash into `~/.local/bin`](#optional-user-installation).

### Keep an agent shell open

When JCore is loaded, JBash automatically groups up to four compatible single reads already waiting in the session. Each keeps its request ID. A script or plan ends the group. The JCore library stays loaded for the whole session. Project searches read the files again each time.

Use `--session` when a trusted runner needs the same directory, functions or variables across several approved requests. At 30 agents, [reusing a shell](benchmarks.md#persistent-agent-throughput) handled **11.67×** as many four-file checks per second as launching JBash for each request.

```sh
target/universal/jbash --session --jobs 2 <<'JSON'
{"id":1,"script":"cd src && export FILE=main.rs"}
{"id":2,"script":"test -f \"$FILE\" && echo \"$FILE\""}
{"id":3,"plan":[{"argv":["/bin/test","-f","main.rs"]},{"argv":["/bin/test","-f","cli.rs"]},{"argv":["/usr/bin/head","-n","1","main.rs"],"after":[0,1]}]}
JSON
```

The first two jobs can run together. The third waits for both to succeed. Shell programs always run in order. Send each request and plan step as a JSON object. Positional arrays fail before execution. Check each result for `status`, `blocked_by`, errors and truncated output.

Keep one private worker per task and project. Approve each operation and close the worker when permissions change. Commands have empty stdin. Use standalone execution for job control or complete large streams. See the [session protocol](session.md) for diagnostics, limits and shutdown.

### Fuse read-only pipelines

JBash automatically runs eligible noninteractive macOS reads and pipelines in the shell with captured output. Use `--no-fuse` when a runner requires separate processes for approval, sandboxing or auditing. `--fuse` remains available for compatibility.

```sh
LC_ALL=C target/universal/jbash -c \
  'find src -name "*.rs" | sort | head -20' > target/source-files.txt

target/universal/jbash -o pipefail -c '
  for file in "$@"; do
    grep -F "fn " "$file" | wc -l || exit "$?"
  done
' inspect src/main.rs src/printf.rs > target/function-lines.txt
```

For example, `jbash -c 'grep -nF item data.txt; sed -n 2,5p data.txt; wc -l data.txt'` can read the same file three times without starting a child. The shared JUtils library accepts regular inputs and buffered output up to 8 MiB. `head`, `tail`, `wc -l`, `wc -c`, `cat FILE | wc -l` and a numeric `sed -n` range read files up to 64 MiB, because they hold one block at a time. Examples include `head -n 2`, `tail -n 3`, `cat`, `cut -b1-20` and `nl -ba`. With byte semantics it also handles `ls -1 DIR`, `cut -c1-20` and `cat FILE | tr a-z A-Z`. A bounded read can feed `wc -l` or a short `head`.

A regular input can feed up to seven filters, for example `cat data | tr -d '\r' | rev | cut -b1-12 | sort | uniq -c` in byte order. With captured output, the shell also handles literal alternatives in `grep -nE 'one|two' data`, repeated fixed patterns, multiple numeric sed ranges, short head and tail counts, multi-file line totals, `ls -t`, `stat -f '%N %z %m'`, numeric `date -u +FORMAT`, `shasum -a 256`, basename, dirname, readlink and realpath. Use sorted, newline-terminated files for `comm -23 a b`. Plain rev, cut, tr, sort and uniq can read inherited regular stdin. Pipes connected from outside the shell and script input are left to the program.

Byte-order operations require C or POSIX semantics. In UTF-8, the shell can also strip ASCII line endings from valid text with `tr` or cut ASCII records. Uncertain cases, including `ls -l`, unsupported formats, large exported environments, nonblocking or read-only output and finite file-size limits, use the ordinary processes. A bounded pipeline prepares every stage before writing, with no speculative reads from external pipes.

Words may use variables, `~`, file patterns, braces and plain sums, for example `sed -n "$((n-5)),$((n+5))p" "$dir"/*.log`. Redirections such as `<file`, `>out`, `>>out`, `2>/dev/null` and `2>&1` and here-documents written to a file stay in the shell too. Two cases go to the programs: a command that could see its own output file, and words whose expansion does something, such as `$(date)`, `${x:=y}` or `$((i++))`.

Behind a pipe the shell also answers `grep` with its usual options, `sed -n '/a/,/b/p'`, `cut -c`, `head`, `tail`, `sort` with `-n`, `-r` and `-u`, `uniq -c` and `cat`, in `en_US.UTF-8` as well as in C. `ls` works with files, several folders, `-t`, `-d`, `-a` and `-A`.

If a script stores the absolute JUtils path in a plain string, `u=~/.local/bin/jutils` followed by `LC_ALL=C "$u" head -n 5 data.txt` can use the same reader. Quote the variable. An unquoted `$u` needs the default field separators. Paths with spaces or glob patterns, arrays, name references and wrappers use ordinary shell execution. Only a bare command name can enter the command cache.

A matching native macOS `jutils` executable can also run reads such as `jutils batch head -n 2 data.txt ::: wc -l data.txt` in the shell. With `COMMAND_MODE` unset or set to `unix2003`, a batch such as `LC_ALL=C ~/.local/bin/jutils batch grep -nF key data.txt :: head -5 ::: cat data.txt :: tail -2` can stay in the shell. Single-file `rg` stages can feed `:: head -5` and an optional `:: cut -c1-200` when `RIPGREP_CONFIG_PATH` is unset. For example, `LC_ALL=C jutils batch rg -n 'error|warning' log :: head -5` selects the first five numbered matches. Use `-nF` for a literal. The reader validates the entire file up to the 8 MiB in-shell limit. Use `["rg","-n","-m","5","error|warning","log"]` for a session read with matching JCore or JUtils MCP. A miss or unsupported stage delegates the entire batch before any output. JBash rechecks the resolved executable on each call. It accepts the paired read ABI in a native binary or in both slices of the universal package built by JUtils. Incomplete packages fall back. Scripts, older binaries and other builds run normally. No write operation uses this library. Run `JBASH_TEST_JUTILS="$PWD/../JUtils/target/release/jutils" cargo test --release --test fusion` after building both tools to include the cross-repository checks. Repeat with `JBASH_TEST_JUTILS="$PWD/../JUtils/dist/jutils"` to check the universal package.

The [Rust dispatcher](../vendor/brush-core/src/fuse.rs) inspects parsed commands after startup files have run. It can also recognize pipelines in scripts, loops, conditions and command substitutions. It checks the shell’s command cache, PATH, functions and options. For eligible pipelines it reads each input anew, prepares all output and passes each stage’s result to the usual `PIPESTATUS`, `pipefail` and `errexit` handling.

| Pipeline | Limits |
| --- | --- |
| `find DIR -name '*.rs' \| sort`, optionally followed by `head -20` | A literal name or one leading star. Optional `-type f` or `-print`. Physical walk up to 64 levels and 2 MiB of results. Sort accepts up to 65,536 records. |
| `find DIR -name 'Cargo.toml' \| wc -l` | Same walk. Counts line breaks, including those embedded in paths. |
| `grep -F TEXT FILE \| wc -l` or `grep -n TEXT FILE \| head -n 3` | One regular text file up to 8 MiB. Fixed strings or simple literal expressions, with optional line numbers. A miss gives grep status 1. |
| `cat FILE \| wc -l` | One regular file up to 64 MiB. Counts newline bytes, including in binary input. |

The shell runs ordinary stages for terminals, active traps, tracing and unsupported arguments, also when its caller ignores SIGPIPE and in mixed locales such as `LC_CTYPE=C` with another `LC_COLLATE`, or when macOS lacks a locale that a variable names, such as `POSIX.UTF-8`. From 64 KiB on, input to a truncating `head` stays on real pipes to preserve possible SIGPIPE behavior. Below that the writer counts as finished, with status 0. A search of folders with `rg` has its own rule, see below. [The tests](../tests/fusion.rs) use macOS kqueue to check that eligible examples actually avoid child processes.

`grep -r` runs inside the shell too, with several readers and with the filters above behind it, in the order and with the messages and codes of macOS grep. Private names that it meets, such as `.git` and `.env`, are left out, also when a script calls `/usr/bin/grep` by its path. `--no-fuse` searches them. With `| head -N` that needs a script that cannot ask for the codes, see below. Then the search ends as soon as `head` has its lines, so it does not name a file that it cannot read when that comes later. It still names a path that is missing. The lines come at the end of the search, so one that is stopped before, for example by a time limit, shows none. With `--no-fuse` they come as they are found. A link or a private folder among the paths, `>file`, options such as `-w`, `-m` or `-c`, more than 64 MiB of lines, and more than 1 GiB, with 8 KiB counted for each file and folder, start the `jutils` that lies next to `jbash`, in every locale. It gives forms it does not know to `/usr/bin/grep`. `grep -o` with a named file starts that `jutils` too where the shell has no answer of its own, such as in front of `python3`, for a file over 2 MiB or for many matches in front of `head`, but only for one or several words with any characters around them. macOS grep can take minutes for those in long lines. Other patterns go straight to `/usr/bin/grep`, which shows the first matches in a large file at once. Without that neighbor, with `--no-fuse` or under a file size limit, `/usr/bin/grep` starts directly.

A `grep` that names a file over 8 MiB starts the same `jutils`, if it has only the options `-n`, `-c`, `-i`, `-v`, `-x`, `-h`, `-E`, `-F` and `-G`. It reads block by block and gives the bytes and codes of macOS grep. With other options, in the background or when a path is private, `/usr/bin/grep` starts.

Common Git reads need no Git process either: `git log -N` with `--oneline` or a `--format` of `%H`, `%h`, `%s`, `%n` and `%%`, `git show REV:FILE`, `git rev-parse NAME`, also with `--short`, `--show-toplevel` or `--is-inside-work-tree`, `git cat-file` with `-e`, `-t` or `-p`, and `git branch --show-current`. All of them work after `-C DIR`, inside `$(...)` and in front of the filters above. The shell reads refs, objects and settings anew each time and goes by its own exported variables. `git status --short`, `git status -sb`, `git status --porcelain` and `git diff` with its most used options are answered in the shell too, with up to six threads for a moment. When their answer goes to a file with `>`, which can be a new file in the list, they start the `jutils` next to `jbash` instead of Git, as `git grep` in the files of the working tree and `git log` with `-S TEXT` or `-G PATTERN` do. For `git log` `jutils` finds the commits on several cores, and Git decides about the uncertain ones. In front of `head`, directly or behind `cut`, `git grep` ends when it has all lines that `head` takes. In a pipeline `git diff`, `git grep` and a search of the history start Git itself when the script can ask for its code, as described below, and the reader may leave early, such as `head` or `grep -q`.

Git itself still runs for every other option, for errors, for settings or `GIT_` variables that could change the answer, for output to a terminal, for an output file that Git could read, and when a filter such as `head -1` can end `git log` early, or `git diff` and `git grep` in a script that can ask for their code. The shell writes its answer in one piece. So behind a pipe around the shell itself, as in `jbash -c 'git diff; echo $? >&2' | head -1`, the code of a diff under 64 KB can be 0 where that of Git is 141. `--no-fuse` always starts Git.

Searches with `rg` need no process either: files, folders, `--files`, input from a pipe or `<file`, inside `$(...)` and in front of the filters above. The shell takes the options that [`jutils rg`](https://github.com/JudeMurphy/JUtils/blob/main/docs/guide.md) knows and gives the same rows as ripgrep, sorted by path. It does so when the `rg` on `PATH` is Homebrew's 15.2 or 16.0, because other releases can have other rules. With `| head -N` a search of folders stops when enough has been found.

A path that does not exist gives the message and code 2 of ripgrep, also into `2>&1` or `2>/dev/null`, and the others are searched. A search can have up to 4,096 words in 64 KiB together with the exported variables, so `rg TEXT tests/*.py` is one too.

ripgrep itself still runs for other options such as `-q` or `-P`, for other errors, for a file over 8 MiB, for private files such as `.env` and keys that the call names, for output to a terminal, in front of loops and other programs, with `RIPGREP_CONFIG_PATH`, and after the script has changed `HOME` or `XDG_CONFIG_HOME`. `--no-fuse` always starts it. A search of folders shows what ripgrep shows, also rows of a key file that is neither hidden nor ignored.

When `head` leaves early, the codes in `PIPESTATUS` depend on how far each program got. For a search of folders JBash gives those that the programs end with on a Mac that has little else to do. The first `rg` has 0. A filter has 141, or 1 if it is an `rg`, when it still had to write: most of them write 16 KiB at a time, `rg` 8 KiB, and `sort` everything at once.

That takes more of the search than `head` shows. When nothing can ask for the codes, the search ends as soon as `head` has its lines. JBash proves it from the parsed `-c` script and from what startup files left behind. `PIPESTATUS`, `pipefail`, `eval`, `source`, `set`, functions, `while`, `case`, arrays, `$(...)` and a command whose name comes from a variable count as questions. So do sessions and script files.

Line counts work across locales. The find pipeline also allows macOS `C.UTF-8` byte collation. In UTF-8 locales, grep fusion accepts valid UTF-8 text and fixed strings without normalization. `grep -n -F 'café' notes | head -2` works like `grep -nF 'café' notes | head -2`. Lines with other letters than ASCII are given to the regular expressions of macOS when `-i`, `\b` or a class is used, also inside the shell. NUL bytes, invalid UTF-8 in a UTF-8 locale and other encodings use the original commands. C and POSIX keep byte matching.

For new optimizations, enable the compatible cases automatically. Cover the default and fallback paths in `tests/fusion.rs` and compare their output, statuses and child creation. The benchmark labels `fused` and `jbash` select fusion and `--no-fuse` respectively.

For `cat file | head -5`, JBash reads at most 64 KiB to decide whether it can run the pipeline itself. At 64 KiB it hands the original pipeline to `cat` and `head` before writing anything. This keeps the upstream exit status and possible `SIGPIPE` in the hands of the programs. The limit applies to the check only. It never truncates the requested output.

For `grep -n entry log | head -5 | cut -c1-20`, the matching JUtils reader checks accumulated output after each block. At 64 KiB of matches JBash starts the original programs, keeping the open input for native grep. Sparse searches still scan to the end and can run entirely in the shell. This threshold counts match output, so a long line can take more than 64 KiB to read.

For long lines, use `u=~/.local/bin/jutils` and `LC_ALL=C "$u" tail -5 build.log | LC_ALL=C "$u" cut -c1-200`. JBash keeps just the selected columns, even when the script names JUtils explicitly. The same rule applies to `head`. A pipeline retains both entries in `PIPESTATUS`. The locale on `cut` determines whether columns count bytes or characters. For these pipelines the shell still delegates files over 8 MiB and ambiguous inputs before writing any bytes.

For one CLI batch use `LC_ALL=C "$u" batch tail -5 build.log :: cut -c1-200`. In an approved JCore or JUtils MCP read send `["preview","tail","5","200","build.log"]`. This returns a byte preview. If the boundary splits a UTF-8 character, decode `out_hex`.

To cap every match, use `LC_ALL=C "$u" batch rg -n 'error|warning' build.log :: cut -c1-200`. Omit `-n` for unnumbered matches. Use `:: head -5` or `:: tail -5` before or after the cut to keep the first or last five hits. The byte limit includes the number and colon. In a UTF-8 locale, CLI `cut -c` counts characters. The equivalent bounded JCore or MCP read is `["preview","rg","200","-n","-m","5","error|warning","log"]` for the first five hits in `log`. For the last five send `["preview","rg","200","-n","tail","5","error|warning","build.log"]`. Check for status 1 on a miss. With `LC_ALL=C`, a single `rg` search followed by `:: head` can stay in JBash when stderr is an inherited blocking pipe. A miss keeps the CLI diagnostic and status 1. If the thread blocks SIGPIPE or the output pipe or socket suppresses it, JBash delegates to JUtils to preserve the status when the reader closes. For an unnumbered search with `head` in a mixed batch or with redirected diagnostics, JBash starts JUtils before scanning. Files over 8 MiB go to the matching JUtils CLI. For large logs the reader can locate the last matches near EOF, skip earlier matching and still validate the entire input.

### Search one file for several terms

Load a small text file once and check each literal with `case`. Run this from the JBash checkout.

```sh
target/release/jbash -c '
  text=$(/bin/cat "$1") || exit 1
  shift
  for term in "$@"; do
    case "$text" in *"$term"*) printf "%s\n" "$term" ;; esac
  done
' search src/main.rs "fn main(" "fn usage(" "fn run("
```

The result lists `fn main(` and `fn run(` in query order. Quoting `"$term"` keeps pattern characters literal. The [log benchmark](benchmarks.md#single-session) uses this loop with 64 hits and 64 misses. For matching lines, binary data or files too large to hold in a shell variable, use a streaming search such as `grep -F`.

A loop such as `git ls-files | while read -r f; do …; done` or `while read -r f; do …; done < <(git ls-files)` reads the pipe in blocks if it goes on to the end of the input and holds only `echo`, `printf`, `read`, tests, arithmetic, assignments and functions of these. Each row still comes out before the loop waits for the next one. With a program, `$(...)`, `break`, `exit` or a signal handler in it, or in a pipeline after `set -e` or `set -u`, it takes single bytes as Bash does, because others may read on.

### Signals and stack limits

JBash runs the main interpreter on a larger guarded stack on the original thread. A signal that ends the shell during `read` can run the EXIT trap even if the writer stays open. When the sender closes the pipe immediately after the signal, the trap still sees the status from before the interrupted read. An ordinary EOF without a signal still fails the read.

On macOS, JBash returns to the initial stack for process creation and stack limit changes. Use `ulimit -s` to inspect the limit inherited by external programs. The interpreter's own stack is separate.

Some supervisors start their programs with CHLD blocked. As Bash does, JBash lets it through for itself and for what it starts, and keeps other blocked signals as they are.

### Which program runs

With `.` or an empty part in `PATH`, a program in the present folder counts as in Bash. A place that the script gave with `hash -p` wins over it. In `PATH=... command` the new `PATH` finds the program, and the remembered places stay as they are. `type`, `command -v` and `hash -t` name the program that the shell would start.

### Waiting for a background job

In a standalone script, save `pid=$!` just after `&`. If you need to stop that job, send `kill "$pid"` and check `wait "$pid"`. A successful `kill` only confirms that the signal was sent. When the default TERM action ends the job, `wait` returns 143. A trap or a blocked signal can change that outcome. The tests cover immediate termination while a subshell starts a command and a blocked USR1 inherited from the caller.

### Stopping a coprocess

In a noninteractive script without job control, JBash starts an external coprocess such as `coproc cat` directly when its words are literal and it has no redirects. The pipes are connected before the shell publishes the PID. An immediate `kill -9 %1` followed by `wait %1` returns 137 for that job. Interrupt and quit signals remain ignored in the coprocess. A function or compound command still uses a subshell.

### Try an interactive session

Start with an isolated home directory and a minimal environment. Type `exit` to leave. Your default shell stays unchanged.

```sh
mkdir -p -m 700 target/demo
env -i HOME="$PWD/target/demo" PATH=/usr/bin:/bin TERM=xterm-256color \
  "$PWD/target/release/jbash" --noprofile --norc -i
```

JBash normally inherits its environment. Noninteractive startup can run `BASH_ENV`. Interactive shells may read `~/.bashrc` and login shells may read `/etc/profile` and a user profile. History defaults to `~/.jbash_history`. A startup file can override that setting.

`JBASH_ENV=/path/setup.sh jbash -c '...'` runs a setup file before the command, so repeated variables and checks live in one place. Only this `-c` call reads it. The variable is removed from the environment, so no program or shell the command starts reads the file too. A missing file ends the call with 127, one with a syntax error with 2, and `exit 77` in the file ends it with 77 before the command. The path is used as written. Keep secrets out of the file.

## Agent skill

The [JBash skill](../.agents/skills/jbash/SKILL.md) helps agents choose a runner while preserving project requirements and explicit interpreters.

| Task in this checkout | Route |
| --- | --- |
| Locate one symbol | With [JUtils MCP](https://github.com/JudeMurphy/JUtils/blob/main/docs/worker.md#codex-and-claude-code) enabled, call `jutils_understand` with `{"root":"src","query":"serve"}`. |
| Inspect independent symbols in one scan | Call `jutils_understand` with `{"root":"src","query":["run","serve"]}`. Check each row. Use `jutils_read` to combine symbols and file excerpts. |
| Run an approved script or pipeline | Use `jbash -c` for one command or [a private session](#keep-an-agent-shell-open) to retain state and schedule dependent jobs. |
| Stream background jobs or show a terminal | Use [JTerm](https://github.com/JudeMurphy/JTerm/blob/main/docs/guide.md#agent-skill). |

JUtils MCP is read-only. Shell execution needs separate approval. A host already running JBash can opt into [in-process reads](session.md#in-process-jutils-reads) with a trusted `--jcore` library. JCore skips private path components during project searches and rejects direct reads inside them. This applies to `reads` requests. Shell scripts retain their normal permissions. [Map suggested tests to approved commands](session.md#choose-a-focused-test-with-a-trusted-runner) before running full verification.

Codex and [Claude Code](https://code.claude.com/docs/en/skills) share the same instructions in this checkout. Both can select the skill automatically. To request it explicitly, use `$jbash` in Codex or type the following in Claude Code.

```text
/jbash Print the JBash version and list the tracked files.
```

[Install the JBash executable](#optional-user-installation) separately. The skill leaves your login shell unchanged.

### Claude Code across projects

From the checkout root, link the skill into your personal skills folder. Keep this checkout in place so the link stays valid.

```sh
mkdir -p "$HOME/.claude/skills" && ln -s "$PWD/.agents/skills/jbash" "$HOME/.claude/skills/"
```

### Codex across projects

From the checkout root, link the same skill into your Codex skills folder. Keep this checkout in place.

```sh
skills="${CODEX_HOME:-$HOME/.codex}/skills"
mkdir -p "$skills" && ln -s "$PWD/.agents/skills/jbash" "$skills/"
```

Skip the link if you already have a `jbash` skill there.

## What runs today

| Use | Tested features |
| --- | --- |
| Interactive terminal | Line editing, history, Tab completion, aliases, Ctrl-C, Ctrl-Z for whole pipelines and `fg`. Pasted lines wait for Return |
| Bash scripts | Functions, indexed and associative arrays, loops, arithmetic, `[[ … ]]`, globbing and parameter expansion |
| Automation | Pipelines, `pipefail`, redirection, heredocs, command and process substitution, traps and PID waits |

Both the universal build and the scalar scanner build matched GNU Bash 5.3.20 in **1,298 comparisons each**, with and without `--fuse`. The [Rust test suite](../examples/compat.rs) checks stdout, stderr, exit status and filesystem changes across 274 fixed cases and 1,024 generated cases. See the [compatibility matrix](compatibility.md) before relying on JBash for a script.

## Inside JBash

For a plain noninteractive `-c`, JBash can run `echo ready`, `printf ready` and [simple quoted formats](../src/printf.rs) such as `printf "%s\n" "$@"` without constructing a shell session. Single and double quotes work when the format contains no active substitutions or shell escapes. Startup hooks, imported functions, redirects, shell options and complex commands still take the interpreter path. If the environment omits the shell or home directory, JBash can read the account record by UID without a second lookup by name.

JBash parses and executes commands itself. GNU Bash serves as a test oracle. The interpreter embeds a patched [Brush core](../vendor/brush-core), the [Brush](https://github.com/reubeno/brush) [parser](../vendor/brush-parser) with one fix, its builtins, and its VT [terminal editor](../vendor/brush-interactive) with support for pasted text.

- **Rust SIMD.** The [literal scanner](../vendor/brush-core/src/literal.rs) uses NEON on Apple Silicon and checks for SSSE3 on Intel. Short inputs and unsupported CPUs take a scalar path. Use `--features rust-scan` to force scalar scanning.
- **Strings and paths.** [Simple printf formats](../src/printf.rs) stream repeated string fields and separators through a bounded buffer after builtin lookup and redirection. In a format `\c` is text, as in Bash. The interpreter appends expanded words directly to the argument list, preserving field boundaries and empty arguments in `"$@"`. The [expander](../vendor/brush-core/src/expansion.rs) joins ordinary variables inside double quotes, reads positional arguments and trims literal prefixes or suffixes without building a pattern. It can read a scalar’s length or copy only the requested part of an ASCII string. It also counts array elements and selects ranges of positional arguments and indexed arrays directly. It replaces plain text as in `${x//a/b}`, also in [loops it runs as a whole](../vendor/brush-core/src/hot.rs), and takes the words of `{1..9}` or `x.{h,c}` as they are. `mapfile` reads in blocks. Complex arithmetic, Unicode string slices, patterns in a replacement and command substitutions use the general expander.
- **Faster decisions.** The [interpreter](../vendor/brush-core/src/interp.rs) can inspect a string in `case` or `[[ ]]` without copying it. Simple patterns such as `src/*.rs` and sets such as `[0-9]*` match directly. Compound patterns, case folding and fallthrough use the general matcher. [File tests](../src/condition.rs) check the filesystem after builtin resolution, without reusing old results.
- **Fewer process launches.** [Simple builtins](../src/main.rs) such as `echo` and `cd` run after normal command resolution. `cd` updates the working directory, `PWD` and `OLDPWD` through the same shell routines, also with flags, `CDPATH` and in physical directory mode. A single pipeline stage no longer needs a heap queue. Eligible external commands use macOS `posix_spawnp`. Commands that need descriptor remapping or foreground terminal control follow the general execution path.
- **Behavior checked against Bash.** The [test harness](../examples/compat.rs) gives both shells identical synthetic inputs in separate directories. [Native tests](../tests/native.rs) exercise 10,000 parser inputs and compare the two scanners byte by byte. [System tests](../tests/system.rs) exercise job control, cancellation and descriptor cleanup.

## Optional user installation

From the repository root, create a link if that name is free. Rebuilding this checkout updates what the link runs.

```sh
mkdir -p "$HOME/.local/bin"
ln -s "$PWD/target/release/jbash" "$HOME/.local/bin/jbash"
"$HOME/.local/bin/jbash" --version
```

To uninstall, remove only a link pointing at this checkout. Keep history and scripts unless you choose to delete them.

```sh
link="$HOME/.local/bin/jbash"
if [ "$(readlink "$link")" = "$PWD/target/release/jbash" ]; then unlink "$link"; fi
```

No changes to `/etc/shells`, `chsh`, system executables or shell startup files are needed. The project is a development build with a local ad hoc signature. It has no notarized installer.

### Use JBash in JTerm

[JTerm](https://github.com/JudeMurphy/JTerm) starts each local session in a Zsh login shell. The optional [JTerm startup rule](../integrations/jterm.zsh) lets Zsh load your usual tool paths, then switches to JBash. Your account login shell, existing tabs and nested Zsh sessions stay unchanged.

After installing `~/.local/bin/jbash`, run these commands from the JBash checkout. They create a dedicated JBash startup file if needed and add one line to `~/.zlogin`.

```zsh
mkdir -p "$HOME/.config/jbash"
touch "$HOME/.config/jbash/interactive"
install -m 600 integrations/jterm.zsh "$HOME/.config/jbash/jterm.zsh"
line='[[ -r "$HOME/.config/jbash/jterm.zsh" ]] && source "$HOME/.config/jbash/jterm.zsh"'
grep -Fqx "$line" "$HOME/.zlogin" 2>/dev/null || printf '\n%s\n' "$line" >> "$HOME/.zlogin"
```

Press **⌘T** in JTerm and run `ps -p $$ -o comm=`. The path should end in `/.local/bin/jbash`. Put any JBash-specific aliases or functions in `~/.config/jbash/interactive`.

To switch new tabs back to Zsh, remove the line referencing `jterm.zsh` from `~/.zlogin`. You can then delete `~/.config/jbash/jterm.zsh`.

## Verify

Build the universal binary first. Set `GNU_BASH` to a trusted GNU Bash 5.3 executable, or omit `--bash "$GNU_BASH"` to use `target/oracle/bash53`. The Rust tests use temporary directories inside `target`, controlled environments and synthetic inputs. Run them without elevated privileges. On a busy machine, add `--jobs 1` to compare one pair of shells at a time.

```sh
cargo fmt --check
cargo clippy --locked --release --all-targets -- -D warnings
export JBASH=target/universal/jbash
cargo test --locked --release
cargo build --locked --release --example compat
target/release/examples/compat --bash "$GNU_BASH" --fuzz 1024
target/release/examples/compat --fuse --bash "$GNU_BASH" --fuzz 1024

# Check the same cases with the portable scanner.
cargo test --locked --release --features rust-scan --test native
cargo build --locked --release --features rust-scan
JBASH=target/release/jbash target/release/examples/compat --bash "$GNU_BASH" --fuzz 1024
JBASH=target/release/jbash target/release/examples/compat --fuse --bash "$GNU_BASH" --fuzz 1024
cargo build --locked --release
```

---

<p align="center">
  <a href="https://github.com/JudeMurphy">Jude Murphy</a> &nbsp; / &nbsp;
  <a href="https://github.com/JudeMurphy/JTerm">JTerm</a> ·
  <strong>JBash</strong> ·
  <a href="https://github.com/JudeMurphy/JUtils">JUtils</a>
</p>

### Compare shell language performance

Use [the benchmark guide](../bench/README.md#loops-function-calls-and-lines) for `compare_shells.py --language`. It checks loops, functions and file input. Add `--extra-shells BIN_DIR DASH_VERSION` to compare additional Dash, Ksh and Zsh builds alongside the macOS binaries.

### Preview benchmarks

On an Apple M3 Ultra running macOS 27, compare native release binaries from 91c9e82 and this revision. Use the [preview harness](../bench/head.py) with fresh shells, cached files and LC_ALL=C. It checks output, stderr and status. Each wave starts 1, 10 or 30 clients. Wall time covers the first launch to last completion. Memory is the median across rounds of each wave's median client peak RSS.

```sh
python3 -I bench/head.py BEFORE AFTER --wide --paired-only --rounds 31 --seed 291120
python3 -I bench/head.py BEFORE AFTER --wide --rounds 3 --seed 291110
python3 -I bench/head.py BEFORE AFTER --tail-cut /absolute/path/to/jutils --rounds 21 --seed 291112
```

The first two runs use four equal lines. In the separate three-round comparison, one client reading 8 MiB four times took 7.45 ms in JBash and 515.24 ms in macOS Dash with native utilities. The last run uses 64-byte lines with the same JUtils executable in all shells. Four batches on the 8 MiB file were faster in 21 of 21 pairs at each concurrency level. Neither test measures cold disk reads or complete agent tasks.
