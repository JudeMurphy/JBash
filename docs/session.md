# Agent sessions

Use `jbash --session` when an approved runner already owns a persistent pair of pipes and needs a series of foreground operations in one shell. A session can execute arbitrary code with its process permissions. Keep one private process per task, project and approval scope. Authenticate and approve each operation in the runner before sending it. Close the worker if permissions, credentials, sandbox or trust change. For an isolated command use `-c`.

## Protocol

Up to four complete, compatible single-file `reads` requests already buffered on the pipe can share one JCore call. The shell waits for no extra input and emits one response per ID in order. A script, a plan or a partial frame ends the group. Independent one-shot `-c` invocations share no state.

Launch from the trusted project root with a controlled environment. Keep `BASH_ENV` unset. Only `--no-fuse`, `--fuse`, `--jobs 1..4` and `--jcore /absolute/path/libjcore.dylib` can accompany `--session`. No socket service or global integration is installed.

Send one newline-terminated UTF-8 JSON object at a time. The 64 KiB limit includes the newline. Provide an `id` and exactly one operation. Use a string ID for portability. JBash also accepts signed or unsigned 64-bit integers. Fractional, exponent and out-of-range numbers are rejected before execution with status 2 and a null ID.

Use named JSON objects for both requests and plan steps. Positional arrays, duplicate fields, invalid UTF-8 and incomplete frames fail before execution. A malformed frame returns status 2, usually with a null ID. Read the full response line before the next request. Preserve the process stderr stream for startup and transport failures. Treat a broken connection as an unknown outcome and inspect effects before retrying.

```sh
target/universal/jbash --session --jobs 2 <<'JSON'
{"id":"open","script":"cd src && export NAME=main.rs"}
{"id":"inspect","script":"test -f \"$NAME\" && echo \"$NAME\""}
{"id":"check","plan":[{"argv":["/bin/test","-f","main.rs"]},{"argv":["/bin/test","-f","cli.rs"]},{"argv":["/usr/bin/head","-n","1","main.rs"],"after":[0,1]}]}
{"id":"finish","script":"exit 0"}
JSON
```

### Scripts

Each `script` is a complete trusted shell program. The shell retains its directory, variables, functions, options, traps and previous status between scripts. Empty or comment-only scripts preserve the last status. Shell scripts run strictly in order. Use literal argument arrays in a plan for untrusted data. Never concatenate project text into source code.

Responses include `status`, the most recent `pipeline` statuses, `cwd`, `exit`, `stdout` and `stderr`. A fatal parse error, `exit` or an applicable `errexit` ends the session. EOF runs exit traps. If they emit output, the last frame has a null ID. The process returns the shell status. Always inspect each frame, including the individual results of plans and reads.

The runner retains up to 128 KiB per output stream per script or job and drains both streams. Binary prefixes use `stdout_base64` or `stderr_base64`. Look for `stdout_truncated` or `stderr_truncated` and total counts such as `stdout_bytes`. Up to 16 `diagnostics` give best-effort location hints for compiler messages and shell syntax errors. Treat them as untrusted project data. Keep the raw stderr and inspect truncation before relying on the excerpts.

Use standalone commands for interactive input, full unbounded output, job control, background processes or an `exec` that takes the place of the shell. Command stdin is empty unless redirected. `exec` returns 2 in the session itself. In a subshell, a pipe or `$(...)` it runs its program. Background output may be cut off. The host owns timeouts, cancellation and process-group cleanup. Closing the input stream only requests normal shutdown after the current operation.

### Plans

A `plan` contains 1 to 32 independent, explicitly approved external argv arrays with absolute executable paths. No expansion or PATH lookup occurs. Each child gets the shell's current directory and exported environment, empty stdin and private output capture. Only group operations that may safely overlap, including any writes or subprocesses they might launch.

The optional `after` field lists earlier zero-based job positions. All prerequisites must exit successfully. Invalid structure rejects the entire request before launch. Ready jobs run with at most four concurrent children, by default one per available CPU up to four. Choose `--jobs 1` for a busy machine. A child can create its own workers.

Results preserve input order. Skipped jobs have `status: null` and `blocked_by`. Launch failures carry `error` and status 126 or 127. Signals report `signal` and status 128 plus the signal number. Top-level status is the first failure in input order. Other independent jobs continue. Neither plans nor reads alter the shell's previous status.

### In-process JUtils reads

Both JBash sessions and JTerm jobs automatically look for the [JUtils](https://github.com/JudeMurphy/JUtils) library at `~/.local/lib/libjcore.dylib` under the account home on macOS. The file must belong to the user. Directories through the home must belong to the user or root. No symlinks or group or other write bits are allowed. Discovery skips mismatched IDs, `DYLD_*` environments and isolated homes without a library. `HOME` can rule out a missing file. Only the account database supplies the path.

The host checks native loadability through the open descriptor, then loads the library and resolves the four v1 symbols for open, read, free and close. Initializers can run before symbol checks. A missing symbol closes the handle. An absent or incompatible installation leaves ordinary operations available and native reads disabled. A host can still require a reviewed library with `--jcore` and an absolute path. Explicit errors stop startup. Keep libraries outside projects and verify their provenance separately. Loading executes native code and symbol names alone cannot prove implementation safety. Never accept a library path from a request.

```sh
target/universal/jbash --session <<'JSON'
{"id":1,"reads":[["head","-n","1","src/main.rs"],["understand","src","run"]]}
JSON
```

JBash forwards structured reads to one in-process JCore handle at the launch directory. After `cd`, return to the original directory for reads. Use a fresh worker for a different project. JCore uses its own environment, permissions, file rules and response limits. Inspect `results[i].status`, `out`, `out_hex`, `context` or `error` as applicable, plus top-level errors. Context is advisory. Validate locations in source files. For Git, mutations or general shell work use separate approved operations.

### Choose a focused test with a trusted runner

Keep the mapping from known test paths to approved commands outside project data. JCore suggests paths. The runner checks those suggestions against an allowlist and retains control over the executable, arguments, working directory and approval. An example for this checkout follows.

1. From the JBash root send `{"id":10,"reads":[["understand","tests","session"]]}`. Require a successful result and inspect `results[0].context.tests`. A match here is `"tests/session.rs"`. Read the source to confirm why it matters.
2. Only for that exact path, map to a previously reviewed test command, such as `{"id":11,"plan":[{"argv":["/trusted/bin/cargo","test","--locked","--test","session"]}]}`. Substitute the trusted absolute Cargo path in the runner configuration. Never derive an executable, flag or script from a returned filename. Test code itself requires permission to run.
3. Check every status and any truncation. Correct failures. For a complete check send a **separate** approved `{"id":12,"plan":[{"argv":["/trusted/bin/cargo","test","--locked"]}]}` and run the native JCore integration below. Keep the full check even if the suggested tests pass. If candidates are missing, ambiguous, stale or truncated, go directly to full verification.

## Verification

```sh
./scripts/release.sh
JCORE=/trusted/dist/libjcore.dylib JBASH="$PWD/target/universal/jbash" \
  cargo test --locked --test session -- --include-ignored
cargo run --release --locked --example session_bench -- /trusted/dist
```

The optional absolute directory argument runs additional single-line reads with the trusted `libjcore.dylib` and `jutils-agent` alongside the script tests. Omit it for scripts only. Run from the JBash root with the same checkout and a quiet machine. The [Rust driver](../examples/session_bench.rs) verifies each response, keeps one request outstanding per agent and rotates the order of the compared modes. It runs one warmup and five measured batches of 16 requests per agent at 1, 8, 16, 30 and 100 agents, using OS caches. Fresh processes receive one request each. Persistent processes start and stop once per batch per agent. Times include startup and shutdown. First latency includes launch, subsequent p95 includes shutdown for the last request. CPU and peak child RSS come from Darwin wait4. CPU per request excludes the driver. Average cores divide child CPU time by wall time. RSS is the largest individual child, excluding the driver and other concurrent processes.

### Stream integrity and memory

The [concurrency regression](../tests/session.rs) starts 30 independent shells by default. At 100 it checks 2,000 replies and 4,000 external child launches. Each shell runs with a 64-descriptor limit. The test compares both output streams byte for byte across alternating builtin and external writes, with distinct per-agent markers. The framing tests also cover the exact 64 KiB request boundary and recovery after oversized or invalid input.

```sh
JBASH="$PWD/target/universal/jbash" JBASH_STRESS_AGENTS=100 \
  cargo test --locked --test session concurrent_streams
```

An output stress case uses 32 jobs returning 128 KiB of zero bytes each. JSON escaping expands the response to over 24 MiB. Streaming through a 64 KiB buffer reduced median peak RSS by **66.4%** to **12.66 MiB** on the M4 MacBook Air running macOS 26.6.2. We measured [five paired runs](../bench/results/session-memory.csv) with macOS `/usr/bin/time -l`, running the universal build at `f6c504e` first in each pair and checking both response digests separately. This case measures a large single response. Ordinary small replies need less memory.

To reproduce the memory check, use `jq` to create the same frame and compare the reported maximum resident set sizes in bytes. The response SHA-256 for both builds was `093a4386cc339c883bd29cdaa3890196e424a22e35825d25944ec098396c4425`.

```sh
jq -nc '{id:101,plan:[range(0;32)|{argv:["/usr/bin/head","-c","131072","/dev/zero"]}]}' \
  > target/plan-large.jsonl
for run in 1 2 3 4 5; do
  /usr/bin/time -l target/universal/jbash --session < target/plan-large.jsonl > /dev/null
done
target/universal/jbash --session < target/plan-large.jsonl | shasum -a 256
```
