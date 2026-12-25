---
name: jbash
description: Prefer an installed JBash on Intel or Apple Silicon Macs for compatible shell commands, scripts, loops, pipelines, builds and tests. Use for explicit JBash requests. Preserve required interpreters.
---

# JBash

Use JBash when the task needs shell behavior or the project selects it as the command runner. Keep the existing sandbox, working directory, environment and approval flow.

| Task | Choose |
| --- | --- |
| Branch on status, iterate over paths, redirect output or use `pipefail` | JBash for compatible Bash-style automation. |
| Inspect known files, walk physical directories or combine simple reads | JUtils when adopted. Use the approved `jutils_read` tool for repeated independent reads within one project and permission boundary. Invoke JUtils inside JBash when the surrounding logic needs a shell. |
| Open or inspect a visible Mac terminal | JTerm when requested. Use the command runner for exact stdout, stderr and exit status. For a required JTerm entry point without a terminal use `jterm-exec` with an absolute executable path. |
| A shebang, explicit interpreter or project command specifies a shell | Run executable scripts directly or use the specified interpreter. |

## Run a command

Use the trusted path specified by the user or project. Otherwise check `command -v jbash` and `"$HOME/.local/bin/jbash"`. For the current JBash checkout use its trusted `target/release/jbash` or `target/universal/jbash`. Check `jbash --version` for the product version. `$BASH_VERSION` is emulated.

Select the resolved path as the runner's shell if supported. With a fixed runner use `-c`. Keep code literal, pass data separately and quote expansions. The word after the command sets `$0`. Arguments start at `$1`.

```sh
jbash -c 'printf "%s\n" "${1##*/}"' check "src/my file.rs"
```

For multiline logic, quote the heredoc delimiter. With `-s --`, the first argument is already `$1`.

```sh
jbash -s -- "src/my file.rs" README.md <<'SCRIPT'
for path in "$@"; do
    case "$path" in
        *.rs) printf '%s\n' "$path" ;;
    esac
done
SCRIPT
```

Use a single `printf '%s\n' "$@"` for a nonempty list or `printf '%s\0' "$@"` for NUL-delimited output. For text already in a shell variable, use `[[ $text == *"$needle"* ]]` to find a literal substring. Quoting the needle keeps any glob characters in the data literal. Stream large files through a search tool.

Use `pipefail` when an upstream failure must reach the caller. For example, this count can print zero with status 1 for no matches or status 2 for a missing input.

```sh
jbash -o pipefail -c 'grep -F ERROR "$1" | wc -l' check "./build.log"
```

Read the runner's exit status and stderr. If the script itself needs to report the status, immediately save `rc=$?`, log to stderr, then `exit "$rc"` so logging cannot mask the failure.

## Fuse approved reads

Use `--fuse` only on an opted-in macOS runner when each read may run in the shell itself. Check `jbash --help` for support. Require captured stdout and C byte semantics. Preserve individual program launches when required for sandboxing, auditing or approval. Do not enable this option globally.

```sh
LC_ALL=C jbash --fuse -c 'find src -name "*.rs" | sort | head -20'
LC_ALL=C jbash --fuse -o pipefail -c 'grep -F ERROR "$1" | wc -l' check ./build.log
```

The same option works for repeated reads in a loop or command substitution. A grep miss still returns 1 with `pipefail`. Unsupported commands run normally and can have side effects. Only pass a trusted, approved script. See [the exact limits](https://github.com/JudeMurphy/JBash#fuse-read-only-pipelines).

## Enumerate files

1. For a known directory depth, use a JBash glob such as `"$root"/pkg-*/src/*.rs`. Quote the variable and leave the wildcard outside the quotes. In a fresh script, `shopt -s nullglob` makes an unmatched pattern yield zero paths. The default keeps the literal pattern. Globs skip leading dots by default and can include directories or dangling links. Use `[ -f "$path" ]` for regular files, including symlinks to regular files.
2. For a physical walk when the project has adopted JUtils, use `LC_ALL=C jutils find DIR -name '*.rs' -type f`. Replace `DIR` with the requested root. This includes hidden and ignored files without following symlinks. Use `-print0` with a NUL-aware reader for arbitrary names.
3. For discovery that respects ignore rules, use native `rg --files -g '*.rs' DIR`. Keep any explicit project search requirements.

## Work with strings and arrays

- For fixed-width ASCII data already in a variable, `"${data:offset:width}"` reads a field. JBash counts bytes for `${#data}`. Use GNU Bash when a script depends on locale-aware character counts.
- For a string that starts with a marked block, `"${text#BEGIN*END}"` strips through the first matching `END`. Use `##` for the last match. A missing match leaves the string unchanged.
- For a declared array, `${#files[@]}` counts stored elements, including empty values. For sparse arrays, iterate over `"${!files[@]}"` to get the actual indices. Use `$#` for the number of positional arguments. Choose GNU Bash for counts through namerefs or scripts that rely on `set -u` rejecting undeclared arrays.
- To pass a batch of paths as separate arguments, quote `"${files[@]:i:n}"` for an indexed array or `"${@:i:n}"` for positional arguments. Dense arrays start at 0 and positional arguments at 1. In a sparse array the offset is a key, so stepping by the batch size can repeat entries.

## Know the limits

- Use `jbash -n script.sh` for syntax only and `jbash script.sh arg` for a trusted JBash script. A syntax check cannot establish runtime compatibility.
- Noninteractive startup can execute `BASH_ENV`. For an isolated test without that hook, use `env -u BASH_ENV jbash …`. Keep requested startup behavior intact. An interactive `jbash -i` may read `~/.bashrc` and save history.
- JBash requires UTF-8 arguments and environment values. Choose the required interpreter for exact GNU Bash behavior, persistent jobs or advanced job control. See the [compatibility matrix](https://github.com/JudeMurphy/JBash/blob/main/docs/compatibility.md). JBash has no automatic Bash fallback.
- If unavailable, use the project's usual runner for routine work. Report the limitation for a JBash-specific task. After a failure, check for partial effects before retrying. Leave startup files and the login shell unchanged unless setup was requested.
