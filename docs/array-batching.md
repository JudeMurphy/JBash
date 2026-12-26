# Batching paths with array slices

This experiment used [build 335e0df](https://github.com/JudeMurphy/JBash/tree/335e0dfb58f03ade9872dc04f557d29ab7e7cfe4). See [current measurements](benchmarks.md#batching-paths).

To prepare source and destination pairs, the [runner](../bench/cases.rs) passes paths as arguments to this Bash script. Each iteration reads the next two fields and prints one line.

```sh
files=("$@")
for ((i=0;i<${#files[@]};i+=2)); do
    printf '%s:%s\n' "${files[@]:i:2}"
done
```

The 16-element variant passes eight pairs to each `printf`. The joined variant uses `IFS=:` and `"${files[*]:i:2}"`. The positional variant reads `"${@:i:2}"` directly, starting at 1. All four variants produce the same bytes on equal input. The [preflight](../examples/bench.rs) checks every byte against a Rust-generated report, checks for empty stderr and requires success. Timed output goes to `/dev/null`.

## How the work scales

Previously every slice expanded the full list into fields before copying the selected range. With a fixed batch size this made total work quadratic. A Darwin `sample` capture of [the control](https://github.com/JudeMurphy/JBash/tree/4fe43494e6b2a87b99b2eec9062a7e7fa8c65570) processing 16,384 paths recorded 171 samples in `_xzm_free` and 72 in `__bzero` at the top of the stack.

The [Rust evaluator](../vendor/brush-core/src/expansion.rs) seeks the first stored array key at or after the offset, then copies only the requested elements. A slice of `k` items from an indexed array of `n` items now takes `O(log n + k)` work plus the bytes copied. Positional slices use a direct iterator offset. JBash retains the original empty-field markers for splitting and quoting.

This path accepts nonnegative decimal offsets and lengths, including variables holding canonical decimal numbers. Expressions with side effects, negative indices, positional offset zero, dynamic values, associative arrays, indirection, namerefs and tracing still use the general evaluator. See [compatibility limits](compatibility.md).

## Paired results

On the [M4 MacBook Air](benchmarks.md#m4-benchmarks), each shell ran one warm-up and five timed rounds in shuffled order. Ratios use unrounded medians. The [seven GNU Bash comparisons](https://github.com/JudeMurphy/JBash/blob/335e0dfb58f03ade9872dc04f557d29ab7e7cfe4/bench/results/batches.csv) included the universal JBash control `4fe4349` in the same rounds. The [16,384-path case and twelve other scripts](../bench/results/batch-controls.csv) compare the two universal JBash builds. GNU Bash 5.3.20 exceeded the 10-second preflight limit at 16,384 paths in a separate pilot, so that case has no GNU Bash ratio.

| Workload | JBash ms | Control ms | Speedup |
| --- | ---: | ---: | ---: |
| 128 paths | 2.89 | 3.22 | 1.11× |
| 1,024 paths | 4.99 | 22.95 | 4.60× |
| 4,096 paths | 11.59 | 292.75 | 25.25× |
| 8,192 paths | 19.08 | 1,139.70 | 59.73× |
| Positional, 4,096 paths | 11.16 | 271.32 | 24.31× |
| 16 at a time, 4,096 paths | 4.96 | 40.26 | 8.12× |
| Joined, 4,096 paths | 11.88 | 287.02 | 24.16× |
| 16,384 paths | 33.82 | 4,486.15 | 132.66× |
| Progress for 12,288 paths | 41.89 | 42.17 | 1.01× |
| Trim 4,096 diagnostics | 2.53 | 2.68 | 1.06× |
| Print a literal | 1.63 | 1.60 | 0.99× |
| Print 8,192 paths | 2.25 | 2.25 | 1.00× |
| Format 4,096 pairs | 2.20 | 2.23 | 1.01× |
| Extract 1,024 names | 10.16 | 10.32 | 1.02× |
| Search 32,768 lines with `case` | 6.93 | 6.76 | 0.98× |
| Search 32,768 lines with `[[ ]]` | 6.83 | 6.72 | 0.98× |
| Build an 8 MiB string | 10.82 | 10.69 | 0.99× |
| Build an 8 MiB array entry | 12.20 | 11.91 | 0.98× |
| Read 16,384 records | 44.48 | 44.95 | 1.01× |
| Agent script | 7.01 | 6.70 | 0.96× |

The 16,384-path script completed **132.66× as fast as the control**. Peak resident memory was 9.14 MiB for JBash and 10.02 MiB for the control. At 8,192 paths JBash was **160.68× as fast as GNU Bash**. The twelve other scripts ranged from 0.96× to 1.06× the control’s speed. The agent script took 7.01 ms vs 6.70 ms.

## Reproduce

Build `4fe4349` in a separate checkout with `./scripts/release.sh`. Set `CONTROL` to the absolute path of its `target/universal/jbash`. Provide GNU Bash 5.3.20 at `target/oracle/bash53` in the current checkout.

```sh
./scripts/release.sh
cargo build --locked --release --example bench
export JBASH=target/universal/jbash
target/release/examples/bench \
  --shells jbash compare gnu-bash --compare "$CONTROL" --sessions 1 --repeats 5 \
  --cases batch-128 batch-1024 batch-4096 batch-8192 batch-args-4096 \
  batch-wide-4096 batch-join-4096 >target/batches.csv
target/release/examples/bench \
  --shells jbash compare --compare "$CONTROL" --sessions 1 --repeats 5 \
  --cases batch-16384 progress-12288 trim-4096 warm-print print-8192 \
  pairs-8192 names-large log-large test-log-large concat-8192 \
  append-assoc-8192 records-16384 agent >target/batch-controls.csv
```
