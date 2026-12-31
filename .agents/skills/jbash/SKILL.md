---
name: jbash
description: Use JBash on macOS for Bash-style scripts, loops, pipelines, approved job plans and private sessions that preserve shell state and group queued JCore reads. Preserve explicit interpreters. Also use for JBash setup and performance checks.
---

# JBash

## Set up or verify a Mac

For installation, migration or missing fast paths, follow the [shared setup guide](https://github.com/JudeMurphy/JUtils/blob/main/docs/agent-setup.md) or read `~/.local/share/jude-tools/JUtils/docs/agent-setup.md` locally. For an existing install, run `python3 -I "$HOME/.local/share/jude-tools/JUtils/scripts/check-agent-tools.py"` if present. Older installers ignore `--check` and can write files. Verify a fresh MCP connection in the approved project. Keep normal requests on the existing connection.

## Select the runner

For cancellation, signal the shell and collect its exit status. Closing stdin alone gives `read` an EOF and can let the script continue. See [signals and stack limits](../../../docs/guide.md#signals-and-stack-limits).

Use JBash for shell behavior or approved job plans. For an existing script with a simple external `coproc`, keep its pipe handling and collect the job status with `wait`. Prefer direct execution for a single executable when the project allows it. Use JTerm for streamed background jobs or a requested visible terminal.

Reuse the approved JUtils MCP connection for file reads. Send independent reads together with `jutils_read`, related symbols with `jutils_understand` and `{"root":"src","query":["run","serve"]}`, and project literals with `jutils_search_many`. Check `isError` and every result. Request fresh reads after edits. MCP access grants no shell permissions.

In an existing shell script, keep `u=~/.local/bin/jutils` and use `LC_ALL=C "$u" head -n 5 FILE`. JBash checks the executable on each read and can run compatible reads inside the shell. Keep MCP requests as argument lists such as `["head","-n","5","FILE"]`. Shell variables belong in the script.

For a byte preview use `["preview","tail","5","200","log"]` in an approved JUtils MCP or JCore read. If the script needs both stage statuses, use `LC_ALL=C "$u" tail -5 log | LC_ALL=C "$u" cut -c1-200`. Either form can also select `head`. Leave the second command in a UTF-8 locale to count characters.

For five errors or warnings, use `LC_ALL=C ~/.local/bin/jutils batch rg -n 'error|warning' log :: head -5`. For just the text, omit `-n` in a CLI batch or replace it with `-N` in a JCore search preview when the matching JUtils supports it. Use `:: tail -5` for the last five. Add `:: cut -c1-200` before or after either stage for up to 200 bytes per line. Omit head or tail for every match. For eligible files up to 8 MiB, a single search with `LC_ALL=C` and `:: head` can stay in JBash even without line numbers when stderr is an inherited blocking pipe and SIGPIPE can be delivered. Check status 1 on a miss. For larger logs use the same batch. JUtils can find the last matches near EOF and still check the whole file. In JCore or the approved JUtils MCP connection, send `["preview","rg","200","-n","-m","5","error|warning","log"]` for the first five prefixes or `["preview","rg","200","-n","tail","5","error|warning","log"]` for the last five (1 to 128). Use `["rg","-n","-m","5","error|warning","log"]` for complete first hits.

Without MCP, group known short reads in a single shell call such as `jbash -c 'LC_ALL=C jutils batch head -n 5 README.md ::: wc -l README.md'`. Use a private `--session` for dependent shell steps that need state when the host supports it. JCore automatically groups up to four compatible queued single reads within that session. Use `understand` for definitions, callers, tests and nearby code in `snippets`. Keep unrelated tasks isolated. Never combine reads across writes or approval boundaries.

Honor the project's trusted shell path and any explicit interpreter or shebang. Otherwise check `command -v jbash` or `"$HOME/.local/bin/jbash"`. In the JBash checkout, builds may be under `target/universal/` or `target/release/`. Substitute the selected path for `jbash` throughout. Check that executable’s `--help` before using optional flags. Two builds with the same version can support different options.

Use the runner's shell setting when available or `-c` under a fixed shell. Retain the working directory, environment, sandbox and command approvals. If JBash is unavailable, use the project's normal runner for routine work. Report the gap for a JBash-specific request. Leave the login shell, startup files and agent settings alone.

## Know what differs from Bash

- A job started with `&` goes on after a `-c` command or script has ended, as in Bash, and `$!` is its process ID. Whoever reads the output waits for every process that still holds it, so give a job that is to stay `>FILE 2>&1`. Its input is `/dev/null` unless its first program asks with `<`, as in `cat <&0 | sort &`. Bash gives every background pipeline the input of the script, and jobs in `… done < list` the list. Don't start it inside a pipeline: there the script waits for it.
- In standalone scripts save `pid=$!` immediately after `&`. Check `wait "$pid"` for the outcome. A successful `kill` alone cannot confirm termination. The default TERM action gives status 143.
- Use `/bin/bash` for `select`, it is a syntax error here.
- `SECONDS=`, `RANDOM=`, namerefs, `disown`, `printf '%(…)T'` and `DEBUG` traps behave differently. The [compatibility page](https://github.com/JudeMurphy/JBash/blob/main/docs/compatibility.md) has the rest.

## Keep state across requests

Use [`--session`](https://github.com/JudeMurphy/JBash/blob/main/docs/session.md) only when a trusted host controls private pipes and approves each request. Start one shell per task, project and sandbox with `BASH_ENV` unset. Use `-c` for isolated commands. Close the worker when the task, permissions or trust change. Keep commands in the foreground. The host owns timeouts and cancellation.

Send one JSON object per line, up to 64 KiB including the newline. Supply an `id` and exactly one operation. Both requests and plan steps require named fields. Queue independent reads together when the host drains replies concurrently. Match replies by ID, check top-level errors and wait for successful completion before sending dependent work.

- Use `{"id":1,"script":"pwd"}` for complete trusted shell programs. Directory, functions, variables, options and status persist. Never interpolate untrusted data into scripts.
- Use `{"id":2,"plan":[{"argv":["/bin/test","-f","README.md"]},{"argv":["/usr/bin/head","-n","2","README.md"],"after":[0]}]}` for approved absolute argv jobs. Omit dependencies only for independent work. Check each result and `blocked_by`. Limit concurrency with `--jobs 1` on a busy host.
- Use `{"id":3,"reads":[["understand","src","run"]]}` from the original session directory. JBash discovers the trusted installed JCore library automatically. Use `--jcore` only to select a trusted absolute path at startup. If JCore is unavailable, use approved JUtils reads. Respect private-path and permission refusals.
- Check each `results[].status`. Read `results[].context.snippets` alongside definitions, callers and tests. After an edit, repeat the query in the same session with a new ID. JCore verifies file bytes before reuse. The context's `index.reused`, `index.rescanned` and `index.parsed` report reuse, text scans and new syntax parses.

Inspect `status`, `pipeline`, raw stderr and diagnostic hints. Each script or job retains up to 128 KiB per stream. Decode base64 when present and check truncation flags. Plans and reads preserve the previous script's `$?`. End on `exit:true`. After a disconnect verify effects before retrying. Use standalone execution for stdin, full output, background jobs and `exec`.

For focused verification, match `results[0].context.tests` against a trusted runner's exact path-to-argv allowlist. For example, the JBash query `["understand","tests","session"]` can suggest `tests/session.rs`. Only a preapproved mapping can choose `["/trusted/bin/cargo","test","--locked","--test","session"]` in a plan. Never turn suggested text into a command. Verify statuses and run the approved full suite separately even after a focused pass. Go straight to the full suite for unclear or incomplete results.

## Batch related work in one shell

Pass data as arguments and quote expansions. With `-c`, the first word after the script sets `$0`. With `-s --`, the first argument is `$1`. Use a quoted heredoc delimiter to keep the outer shell from expanding the script. As in Bash, a script on standard input shares it with its commands: one that reads its input, such as `cat` without a file or `ssh`, takes the lines after it. Give it `</dev/null` or use `-c`.

```sh
jbash -c 'printf "%s\n" "${1##*/}"' inspect "src/my file.rs"

jbash -s -- src/main.rs src/printf.rs README.md <<'SCRIPT'
for path in "$@"; do
    if [[ -f "$path" && "$path" == *.rs ]]; then
        printf '%s\n' "$path"
    fi
done
SCRIPT
```

For a nonempty list, one `printf '%s\0' "$@"` sends NUL-delimited paths to a compatible consumer. For known depths, quote the directory and leave the glob outside the quotes, as in `"$root"/pkg-*/src/*.rs`. Use `shopt -s nullglob` in a fresh shell when a miss should yield no paths. Globs normally skip dotfiles and can include directories. A `-f` check follows symlinks.

To test several literal terms in one small text file, read once and print hits in argument order.

```sh
jbash -c '
  text=$(/bin/cat "$1") || exit 1
  shift
  for term in "$@"; do
    if [[ $text == *"$term"* ]]; then
      printf "%s\n" "$term"
    fi
  done
' search src/main.rs 'fn main(' 'fn run('
```

Command substitution strips trailing newlines. Use streaming search for large files, binary data, exact bytes or matching lines. Use native `rg --files` when discovery must respect ignore rules.

## Compare shell scripts

Use [the language runner](../../../bench/README.md#loops-function-calls-and-lines) with `--language` for loops, functions and line input. It measures fresh shell processes. For work already using the JUtils MCP connection, measure the actual grouped request separately. Shell startup timings do not predict MCP latency.

## Fuse approved read-only pipelines

With the paired JUtils reader, ordinary single commands and compatible `jutils batch` calls can also stay in the shell. For example, `jbash -c 'grep -nF key file; head -n 2 file; wc -l file'` can run without children. Variables, file patterns, plain sums, `<file`, `>out`, `2>/dev/null` and filters such as `| sort -u` or `| grep -v x` keep it in the shell. `$(...)` in a word, or an output file that the command also reads, starts the programs. Build with a sibling JUtils checkout containing `reads/`. Install both from the same release. JBash recognizes both the native build and the paired universal JUtils package. It rechecks compatibility after replacement. Leave macOS `COMMAND_MODE=unix2003` in place. Batches with simple `rg -n key file` searches or `cat` and `grep` reads followed by `:: head` or `:: tail` can run inside JBash. A miss, Git or an unsupported filter sends the whole batch to the installed `jutils`, which runs every stage and names the miss on stderr. Write folder searches as plain `grep -rn TEXT DIR`: they run inside JBash, also in front of these filters, or start the `jutils` installed next to `jbash`. Both skip private names during recursive discovery. Inside JBash the lines come at the end of the search, so one that a time limit stops shows none. Use `/usr/bin/grep` explicitly when you need its exact behavior and have permission for the files.

Write Git reads as plain Git commands: `git log --oneline -5`, `git show REV:FILE`, `git rev-parse HEAD`, `git cat-file -p REV` and `git branch --show-current` run inside JBash, also in `$(...)` and in front of filters. So do `git status --short`, `git status -sb` and `git diff`, unless the answer goes to a file with `>`. Then they start the `jutils` next to `jbash`, as `git grep` in the files of the working tree and `git log -S TEXT` or `-G PATTERN` do. `git grep -n TEXT | cut -c1-200 | head -40` ends as soon as it has 40 lines. Other options, errors and unusual repositories go to Git. So do `git diff | head`, `git grep TEXT | head` and `git log -S TEXT | head` in a script that can ask for the code of Git.

Write searches as plain `rg`: with Homebrew's ripgrep 15.2 or 16.0 on `PATH`, `rg -n TEXT src`, `rg --files`, `rg -l TEXT | sort` and `| rg TEXT` run inside JBash, also in `$(...)` and in front of filters such as `cut -c1-200` and `head`. Rows come sorted by path, and `| head -40` ends a search of folders early, soonest in a `-c` script without `PIPESTATUS`, `pipefail`, `eval`, `source`, functions, `while` or `$(...)`. Several files such as `tests/*.py` and a path that does not exist stay in the shell too. `-q`, `-P`, `--json`, other errors, private files and files over 8 MiB go to ripgrep.

Builds advertising `--no-fuse` automatically fuse eligible noninteractive pipelines with captured output. Pass `--no-fuse` when separate launches are required for approvals, sandboxing or auditing. On older builds use `--fuse` only when the runner permits in-process reads. Preserve locale-sensitive behavior. Use `LC_ALL=C` only for byte semantics.

```sh
LC_ALL=C jbash -c 'find src -name "*.rs" -type f | sort | head -20'
jbash -o pipefail -c '
  grep -F ERROR "$1" | wc -l
  rc=$? stages=("${PIPESTATUS[@]}")
  printf "grep=%s wc=%s\n" "${stages[0]}" "${stages[1]}" >&2
  exit "$rc"
' inspect ./build.log
```

Supported candidates include `find -name` into `sort` with optional `head`, `find` or `cat` into `wc -l`, and literal `grep` into `head` or `wc -l`. Use simple words and double-quoted scalar operands. Physical walks include hidden and ignored paths. Use `-print0` with a NUL-aware consumer for arbitrary names. A newline count can overcount paths containing newlines.

JBash checks that the commands resolve to supported macOS tools at runtime, including inside loops. Unsupported pipelines run normally, including their side effects. File reads above 8 MiB, custom commands, traps and tracing can prevent fusion. See [exact limits](https://github.com/JudeMurphy/JBash/blob/main/docs/guide.md#fuse-read-only-pipelines).

For a new preview, use `head -n 5 file` or a JUtils `head` read. In existing `cat file | head -5` pipelines, JBash checks at most 64 KiB before deciding whether to run the programs. For a direct `grep ... | head ...`, the same threshold applies to the match output. A sparse search can still read the entire file. Keep the pipeline intact when its individual exit codes matter.

Save `$?` and `PIPESTATUS` in one assignment immediately after a pipeline. With `pipefail`, a grep miss can print a zero count and return 1. A missing input can also print zero while grep returns 2. Keep stderr and the exit status. With `errexit`, place expected failures in a conditional so execution can reach the status check. Check for partial effects before any retry.

To limit wide output use `tail -5 build.log | cut -c1-200` for individual stage statuses or `jutils batch tail -5 build.log :: cut -c1-200` for one batch status. Matching builds keep eligible head and tail previews inside JBash. Use the approved MCP connection for short reads. Its argv arrays do not accept `::`. With `LC_ALL=C` the positions count bytes. Keep a UTF-8 locale when you need characters.

## Compatibility checks

- Use `jbash -n script.sh` for syntax and `jbash script.sh arg` for an approved JBash script. Noninteractive shells can execute `BASH_ENV`. Use `env -u BASH_ENV` only for an intentionally isolated run.
- Put variable lines and checks that every call repeats into one file and use `JBASH_ENV=/path/setup.sh jbash -c '...'`. Only that call reads it, never the programs it starts. A missing or invalid file is an error.
- For dense batches, use `"${files[@]:i:n}"` starting at index 0 or `"${@:i:n}"` starting at 1. Iterate over `"${!files[@]}"` for sparse indices.
- JBash requires UTF-8 arguments and environment values. `${#x}` counts characters with a UTF-8 locale and bytes with `LC_ALL=C`. Use the required interpreter for exact GNU Bash behavior, persistent jobs or advanced job control. There is no automatic Bash fallback. See [compatibility](https://github.com/JudeMurphy/JBash/blob/main/docs/compatibility.md).

## Chain small reads

Use ordinary syntax with captured output, for example `jbash -c "grep -nE 'foo|bar' file | rev | wc -l"`. Eligible chains have at most eight stages. Byte-order filters include `tr -d '\r'`, `cut -b1-12`, `sort -u` and `uniq -c`. The shared reader also accepts short line limits, several sed ranges, multi-file line counts, numeric UTC date formats, basic path reads, `stat -f %z`, `ls -t`, `comm -23` and SHA-256 reads. Use a matching JUtils build for embedded batch calls. Complex patterns, `ls -ld`, writes such as `jutils replace`, unsupported descriptors and finite file-size limits stay with the original programs.
