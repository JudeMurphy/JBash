# JBash milestone 1 · 2026-12-24

The first checkpoint is a native M4 executable with exact regression tests, a PTY exercise, and measured workload baselines. It remains experimental. See the [case matrix](compatibility.md) and [measurement record](performance.md). No default shell, system executable or existing Bash installation was changed.

## Source map

1. [CLI](../src/cli.rs) and [entry point](../src/main.rs) handle arguments, credential-ID checks, startup selection, a guarded status-only path, parse-only execution, a current-thread Tokio runtime and terminal input. Blocking tasks can use worker threads. [Wait](../src/wait.rs) handles PID and job lookup and next-completion waits.
2. [Brush core](../vendor/brush-core) is a source patch of the MIT-licensed [0.6.0 crate](https://crates.io/crates/brush-core/0.6.0), archive SHA-256 `396ad7b0278bde970da6598d0d2c11eac2516d2b17bae188d1e7ba8ab9a5e886`. Cargo applies the local path throughout the dependency graph. The packaged manifest, source, examples, tests, migration note, README and [license](../vendor/brush-core/LICENSE) were retained. Brush parser 0.5.0, builtins 0.3.0, interactive 0.5.0 and the argument adapter 0.1.0 are locked dependencies. GNU Bash source and binaries are excluded.
3. When rebasing the core, preserve the `rust-scan` feature and `src/literal.rs`, the literal check in `expansion.rs`, the empty mapping guard in `sys/unix/commands.rs`, and the changes to `interp.rs`, `jobs.rs`, `processes.rs`, `results.rs`, `traps.rs`, `sys/unix.rs` and `sys/unix/pending.rs` for PID tracking, wait status, cancellation and traps. Check `history.rs` and `wellknownvars.rs` for private, separate history.
4. [Release verification instructions](../README.md#verify) cover project tests. No JBash tests were waived. The upstream dependency suites and full GNU/POSIX suites are outside this checkpoint. The working tree keeps generated profiles, temporary fixtures, builds, local indexes and the private oracle out of Git. No redistribution license has been selected for original JBash code. Before distributing binaries, review dependency notices and signing requirements.

## Next work in priority order

1. Extend native job handling to dynamic arguments, redirects and background pipelines, including retention of completed PID status, cancellation during waits and foreground group ownership. Add PTY cases before changing the launcher.
2. Add oracle cases for incremental parsing, aliases, option changes, errors, startup ordering, invalid encodings and nested expansion. Recheck signal handling around foreground commands, ignored inherited signals and shell-only termination.
3. Profile ordinary startup and expansions against macOS Bash and Dash. Keep warm no-op results separate. Repeat on a controlled cold host and use longer session runs to assess memory and descriptors over time.

A separate offline release build from the staged source tree produced a byte-identical binary on this Mac. Both SHA-256 digests were `b8a2e65a9c59f078c295f8e3d920c2ea44e9f556492d9b7f390a580dfa42cefb`. The clean build also passed the 339-case comparison and seven system tests. This verifies repeatability on one host with a populated Cargo cache.
