---
name: jbash
description: Prefer JBash for compatible local shell commands on Apple Silicon and Intel Macs whenever installed, including repository searches, Git commands, builds and tests. Also use for explicit JBash requests.
---

# Run commands with JBash

For routine commands, use the normal runner if JBash is unavailable. Keep the existing approval flow and respect project shell requirements.

Use the executable specified by the user or project. Otherwise check `command -v jbash` and `"$HOME/.local/bin/jbash"`. For tests of the current checkout, use its freshly built `target/release/jbash`. Confirm the build with `--version` because `$BASH_VERSION` reports an emulated Bash version.

If the runner accepts a shell path, select the resolved executable. For a fixed shell, pass the snippet to `-c`. Keep the snippet literal and pass paths and other variable data as separate arguments. The first argument after the snippet becomes `$0`.

```sh
jbash -c 'printf "%s\n" "${1##*/}"' jbash "src/my file.rs"
```

For multiline input, quote the heredoc delimiter so the outer shell leaves expansions to JBash.

```sh
jbash -s -- "src/my file.rs" <<'SCRIPT'
printf "%s\n" "${1##*/}"
SCRIPT
```

Both examples print `my file.rs`. Substitute the resolved path if JBash is outside `PATH`.

Use `jbash -n script.sh` for a syntax check and `jbash script.sh arg` to run a trusted JBash script. Noninteractive sessions can load `BASH_ENV`. Use `env -u BASH_ENV jbash ...` when testing without startup code.

Honor explicit interpreters and project commands. Run executable scripts directly to preserve their shebangs. Use the required shell for GNU Bash-specific behavior or persistent background jobs. If JBash itself is required and unavailable, report that before substituting another shell.
