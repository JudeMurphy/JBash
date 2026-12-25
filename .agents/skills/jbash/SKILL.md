---
name: jbash
description: Use JBash for Bash-style scripts, path loops, conditionals, redirection, pipeline status and opt-in pipeline fusion on macOS when the project uses JBash or the user requests it. Preserve explicit interpreters.
---

# JBash

## Select the runner

Use JBash when the work needs shell behavior. For an executable and arguments alone, prefer direct execution when the project allows it. For independent file reads, use JUtils or an approved `jutils_read` tool when available. Use JTerm for a requested visible terminal.

Honor the project's trusted shell path and any explicit interpreter or shebang. Otherwise check `command -v jbash` or `"$HOME/.local/bin/jbash"`. In the JBash checkout, builds may be under `target/universal/` or `target/release/`. Substitute the selected path for `jbash` throughout. Check that executable’s `--help` before using optional flags. Two builds with the same version can support different options.

Use the runner's shell setting when available or `-c` under a fixed shell. Retain the working directory, environment, sandbox and command approvals. If JBash is unavailable, use the project's normal runner for routine work. Report the gap for a JBash-specific request. Leave the login shell, startup files and agent settings alone.

## Batch related work in one shell

Pass data as arguments and quote expansions. With `-c`, the first word after the script sets `$0`. With `-s --`, the first argument is `$1`. Use a quoted heredoc delimiter to keep the outer shell from expanding the script.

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

## Fuse approved read-only pipelines

Use `--fuse` only if the selected binary advertises it, the runner opts in and every stage may run inside the shell. Require captured nonterminal stdout and exported `LC_ALL=C` or `POSIX` when byte semantics fit. Omit the flag when separate launches are required for approvals, sandboxing or auditing.

```sh
LC_ALL=C jbash --fuse -c 'find src -name "*.rs" -type f | sort | head -20'
LC_ALL=C jbash --fuse -o pipefail -c '
  grep -F ERROR "$1" | wc -l
  rc=$? stages=("${PIPESTATUS[@]}")
  printf "grep=%s wc=%s\n" "${stages[0]}" "${stages[1]}" >&2
  exit "$rc"
' inspect ./build.log
```

Supported candidates include `find -name` into `sort` with optional `head`, `find` or `cat` into `wc -l`, and literal `grep` into `head` or `wc -l`. Use simple words and double-quoted scalar operands. Physical walks include hidden and ignored paths. Use `-print0` with a NUL-aware consumer for arbitrary names. A newline count can overcount paths containing newlines.

JBash checks that the commands resolve to supported macOS tools at runtime, including inside loops. Unsupported pipelines run normally, including their side effects. File reads above 8 MiB, custom commands, traps, tracing and in-pipeline redirections can prevent fusion. See [exact limits](https://github.com/JudeMurphy/JBash#fuse-read-only-pipelines).

Save `$?` and `PIPESTATUS` in one assignment immediately after a pipeline. With `pipefail`, a grep miss can print a zero count and return 1. A missing input can also print zero while grep returns 2. Keep stderr and the exit status. With `errexit`, place expected failures in a conditional so execution can reach the status check. Check for partial effects before any retry.

## Compatibility checks

- Use `jbash -n script.sh` for syntax and `jbash script.sh arg` for an approved JBash script. Noninteractive shells can execute `BASH_ENV`. Use `env -u BASH_ENV` only for an intentionally isolated run.
- For dense batches, use `"${files[@]:i:n}"` starting at index 0 or `"${@:i:n}"` starting at 1. Iterate over `"${!files[@]}"` for sparse indices.
- JBash requires UTF-8 arguments and environment values. String length counts bytes. Use the required interpreter for locale-sensitive character counts, exact GNU Bash behavior, persistent jobs or advanced job control. There is no automatic Bash fallback. See [compatibility](https://github.com/JudeMurphy/JBash/blob/main/docs/compatibility.md).
