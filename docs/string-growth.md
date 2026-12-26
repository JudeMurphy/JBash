# Growing strings in JBash

This is the [string growth experiment](https://github.com/JudeMurphy/JBash/tree/5c505027962a0b9c0c9240e1502bb88bd6b66bff) on build `5c50502`. See the [README](benchmarks.md#m4-benchmarks) for current measurements.

On December 25, 2026, the M4 MacBook Air described in the [README](benchmarks.md#m4-benchmarks) ran both universal releases natively. The [paired results](../bench/results/growth.csv) contain seven interleaved trials per build after a byte-for-byte preflight and a warm-up. The `compare` rows use the JBash release from before this change ([3b8d610](https://github.com/JudeMurphy/JBash/tree/3b8d610f4136c5ba04a2e44e93536b910e2c8678)). Times include startup and writing the final result to `/dev/null`.

## What changed

For `report="$report$part"`, expanding the full right-hand side on every iteration repeatedly copies the accumulated prefix. In a separate profile of 8,192 iterations, Darwin `sample` found 790 of 834 main-thread samples in `_platform_memmove`. The [expander](../vendor/brush-core/src/expansion.rs) now evaluates the suffix before mutation and the [interpreter](../vendor/brush-core/src/interp.rs) reuses the string’s allocation. This also preserves the old value of repeated references like `v="$v:$v"`.

This optimization requires a plain string in the visible scope. Tracing, assignments local to a command, integer and case-transforming assignments, arrays, namerefs and substitutions keep their existing behavior. The same assignment routine still checks read-only status and exports. Separately, `[[ ]]` can now inspect a scalar by reference when testing its length or matching a simple pattern. A variable on the pattern side must be quoted to use literal matching.

## Measurements

Each iteration adds 1 KiB, and preflight verifies every output byte. Speedup divides the control median by the candidate median before rounding.

| Output | Control ms | JBash ms | Speedup | Control peak MiB | JBash peak MiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| 128 KiB | 2.82 | 2.60 | 1.08× | 5.19 | 4.77 |
| 1 MiB | 12.98 | 3.60 | 3.61× | 12.64 | 8.42 |
| 4 MiB | 323.11 | 7.57 | 42.70× | 272.30 | 22.80 |
| 8 MiB | 1,376.89 | 11.57 | **119.02×** | 532.34 | 39.27 |

The 128 `[[ ]]` queries over 32,768 lines improved from 8.68 to 6.59 ms (1.32×). Six other controls ranged from 0.99× to 1.01×. The agent script took 6.57 ms versus 6.48 ms. The large improvement applies specifically to long strings built a piece at a time.

## Repeat the paired comparison

Build the control with `./scripts/release.sh` in a separate checkout of `3b8d610`. Set `CONTROL` to the absolute path to its `target/universal/jbash`. From the current checkout run

```sh
./scripts/release.sh
cargo build --release --locked --example bench
export JBASH=target/universal/jbash
target/release/examples/bench \
  --shells jbash compare --compare "$CONTROL" --sessions 1 --repeats 7 \
  --cases concat-128 concat-1024 concat-4096 concat-8192 test-log test-log-large \
  large case-8192 print-loop paths-2048 file-tests agent >target/growth.csv
```

## GNU Bash control

The [five-run comparison](https://github.com/JudeMurphy/JBash/blob/5c505027962a0b9c0c9240e1502bb88bd6b66bff/bench/results/scalars.csv) uses the same scripts and inputs with GNU Bash 5.3.20. The 4 MiB case ran separately. The runner waits up to ten seconds for a shell to exit and return its output before comparing bytes. GNU Bash exceeded this deadline in preflight, so there is no timed sample or speedup for that size. To check that case independently, run

```sh
target/release/examples/bench --shells gnu-bash --sessions 1 --repeats 1 --cases concat-4096
```
