# JBash milestone 1 · 2026-12-24

> Historical M4-only build. See the [current universal build and measurements](benchmarks.md#m4-benchmarks).

The first checkpoint is a native M4 executable with exact regression tests, a PTY exercise, and measured workload baselines. It remains experimental. See the [case matrix](compatibility.md) and [measurement record](performance.md). No default shell, system executable or existing Bash installation was changed.

## Six-shell comparison

The reference build for this pass is `25bce0b`. Its source still matches the executable measured in the expansion follow-up. The updated M4 release has SHA-256 `1aa4de77acae03c388cdebccefbdb76ab78a112006050116bb4a861044d23224`. Both it and the scalar build passed 1,145 exact comparisons, three native tests and seven Darwin system tests.

A clean offline rebuild produced a byte-identical executable and passed 377 exact comparisons and all seven system tests. The [performance record](performance.md#six-shell-performance-target) separates the path and log gains from the 11 standard workloads. Startup remains a priority. The two agent runs disagree on the p95 ranking.

When updating Brush, preserve the quoted field handling in `expansion.rs`, the guarded string matches in `patterns.rs` and the one-shot parse in `shell/execution.rs`. The optional registration hook in `builtins.rs` lets [condition.rs](../src/condition.rs) borrow resolved `test` and `[` operands. JBash installs the hook before startup files run. Keep function lookup, redirects, traps and builtin enablement ahead of this check. The [Cargo configuration](../.cargo/config.toml) sets the oldest macOS. The linker chooses the form of the fixups from it.

## Expansion follow-up

Preserve three more patches when updating Brush. In `patterns.rs` a plain delimiter next to a single wildcard uses a forward or reverse search. In `expansion.rs` unanchored, case-sensitive literal replacements use Rust string operations after word expansion. In `commands.rs` a parsed, standalone stdin file redirect reads directly in a blocking task with cloned shell state. Other command substitutions still drain a pipe concurrently. Failed file opens return a substitution status so the outer command can handle the error.

Both scanner configurations passed the [expanded regression suite](compatibility.md). The benchmark name `compare` in the follow-up CSVs refers to the original release built from `d136d09`. Keep the small fixtures alongside the large ones when rechecking [performance](performance.md).

A clean offline rebuild of the follow-up produced the same ARM64 executable as the measured build, SHA-256 `a2f1c25a288bddce9bd05feb1aab2722c231943d0c25a37aa867ea0ed0429a63`. The rebuild passed 357 exact comparisons and all seven system tests on the same Mac. The main release and scalar build each passed 1,125 exact comparisons.

## Source map

1. [CLI](../src/cli.rs) and [entry point](../src/main.rs) handle arguments, credential-ID checks, startup selection, a guarded status-only path, parse-only execution, a current-thread Tokio runtime and terminal input. Blocking tasks can use worker threads. [Wait](../src/wait.rs) handles PID and job lookup and next-completion waits.
2. [Brush core](../vendor/brush-core) is a source patch of the MIT-licensed [0.6.0 crate](https://crates.io/crates/brush-core/0.6.0), archive SHA-256 `396ad7b0278bde970da6598d0d2c11eac2516d2b17bae188d1e7ba8ab9a5e886`. Cargo applies the local path throughout the dependency graph. The packaged manifest, source, examples, tests, migration note, README and [license](../vendor/brush-core/LICENSE) were retained. [Brush interactive](../vendor/brush-interactive) is a patch of [0.5.0](https://crates.io/crates/brush-interactive/0.5.0), archive SHA-256 `d2beba625526bcfc9298aa37e08286191045da4adfdc9604ff8ae9b2d4cc3d40`. Its changes are in `src/vt` and marked `JBash:`. Brush parser 0.5.0, builtins 0.3.0 and the argument adapter 0.1.0 are locked dependencies. GNU Bash source and binaries are excluded.
3. When rebasing the core, preserve the `rust-scan` feature and `src/literal.rs`, the literal check in `expansion.rs`, the empty mapping guard in `sys/unix/commands.rs`, and the changes to `interp.rs`, `jobs.rs`, `processes.rs`, `results.rs`, `traps.rs`, `sys/unix.rs` and `sys/unix/pending.rs` for PID tracking, wait status, cancellation and traps. Check `history.rs` and `wellknownvars.rs` for private, separate history.
4. [Release verification instructions](guide.md#verify) cover project tests. No JBash tests were waived. The upstream dependency suites and full GNU/POSIX suites are outside this checkpoint. The working tree keeps generated profiles, temporary fixtures, builds, local indexes and the private oracle out of Git. No redistribution license has been selected for original JBash code. Before distributing binaries, review dependency notices and signing requirements.

## Next work in priority order

1. Extend native job handling to dynamic arguments and redirects, including retention of completed PID status, cancellation during waits and foreground group ownership. Add PTY cases before changing the launcher.
2. Add oracle cases for incremental parsing, aliases, option changes, errors, startup ordering, invalid encodings and nested expansion. Recheck signal handling around foreground commands, ignored inherited signals and shell-only termination.
3. Profile ordinary startup and expansions against macOS Bash and Dash. Keep warm no-op results separate. Repeat on a controlled cold host and use longer session runs to assess memory and descriptors over time.

For the initial commit `d136d09`, a separate offline release build from the staged source tree produced a byte-identical binary on this Mac. Both SHA-256 digests were `b8a2e65a9c59f078c295f8e3d920c2ea44e9f556492d9b7f390a580dfa42cefb`. The clean build also passed the 339-case comparison and seven system tests. This verifies repeatability on one host with a populated Cargo cache.
