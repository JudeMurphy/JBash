---
name: jbash
description: Fast Bash-style shell for macOS. Use it for shell commands with loops, pipes, variables or several steps, in place of bash and zsh, unless a script or project names its interpreter. Also use it when asked to install, set up, update, check or remove JBash, JUtils or JTerm, in any wording.
metadata:
  version: "1.0.2"
---

# JBash

From the repository root, run `git ls-files '*.rs'` in JBash. Quote the pattern so Git sees it even when files match in the current directory. Use `-z` for NUL-delimited paths. JBash delegates unsupported index formats and path patterns to Git.

`~/.local/bin/jbash -c '...'` runs the Bash you know. Loops and functions are faster than in Bash, and common reads run inside the shell without a new process. A shebang, a runner or an interpreter that the project names comes first. Do not change the login shell.

For a reviewable list of shell commands, use `printf 'git add -- %q\n' "$file"`. To pass paths to a NUL-aware consumer, use `printf '%s\0' "$file"` directly. Keep NUL bytes out of shell variables. Use `jutils_read` on the shared JUtils MCP connection for project reads. Run scripts separately with approval. Check the shell with `jbash --version`.

| You want to | Use | Instead of |
| --- | --- | --- |
| Run a shell line with loops, pipes or variables | `jbash -c '...'` with the data as arguments: `jbash -c 'for f in "$@"; do ...; done' x "$file"` | `zsh`, `bash` |
| Read and search inside a script | Plain `grep -rn`, `head`, `sed -n`, `wc`, `git status --short`, `git diff`, `git log --oneline`, `git grep`. They run inside JBash or through JUtils | A wrapper of your own |
| Search a folder in a script | `~/.local/bin/jutils rg -n TEXT DIR`. Plain `rg` only when ripgrep is installed | `grep -r` with build output |
| Search a file over 8 MiB | Plain `grep` with `-n`, `-c`, `-i`, `-v`, `-x`, `-h`, `-E` or `-F`. JUtils next to `jbash` runs it | `grep -w`, `-o` or `-A` and `sed -n '/x/p'`, which start the slow macOS program |
| Several reads, no loop | `jutils batch`, see the skill `jutils` | A shell line for each |
| Several slow commands at once | `jterm-jobs`, see the skill `jterm` | `a & b & wait` |
| A test or a build | `jutils run COMMAND` or the runner of the project | `COMMAND \| tail` |
| Keep variables and folder between calls | `jbash --session`, only from a host that holds its pipes | A new shell for each step |

## Know this

- `grep -r` leaves out private names such as `.env` and `.git`. `jbash --no-fuse -c '...'` searches them.
- A few rare things differ from Bash. [All differences](https://github.com/JudeMurphy/JBash/blob/main/docs/compatibility.md).
- Functions around a program, such as the `rg`, `grep` and `find` that Claude Code defines with `(exec -a NAME ...)`, work in pipes, `$(...)`, jobs and `--session`.
- Give a loop that waits a limit. `until ... | grep -q TEXT` never ends when its search can't run. `jutils wait --timeout 600000 text FILE TEXT` does.
- Save `$?` and `PIPESTATUS` in one assignment right after the pipeline.
- A job started with `&` goes on after the script. Give one that is to stay `>FILE 2>&1`, and check the others with `wait "$pid"`.
- A script on standard input shares it with its commands. Use `-c`, or give them `</dev/null`.
- `--no-fuse` starts every program as its own process, for approvals or auditing.
- JBash is not a sandbox. Every command needs the same approval as in Bash. Check for partial effects before you repeat a write.

## More, only when needed

- [Details](references/details.md): what runs inside the shell, sessions and job plans, exact limits.
- **Install, set up, update, check, remove** any of the three tools: [setup guide](https://github.com/JudeMurphy/JUtils/blob/main/docs/agent-setup.md), or `~/.local/share/jude-tools/JUtils/docs/agent-setup.md`.
