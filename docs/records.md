# Extracting fields from fixed-width records

This experiment used [build fc694ec](https://github.com/JudeMurphy/JBash/tree/fc694ec421fcb4bfd703ec249dbe6387b4ed3da5). See [current measurements](benchmarks.md#reading-fixed-width-records).

The [Rust benchmark](../bench/cases.rs) creates an ASCII manifest of 512-byte records. Each starts with an eight-digit identifier followed by a path, spaces and a newline. The shell reads the manifest once. Each argument after the path gives the offset of a record. The script prints one ID per line.

```sh
data=$(<"$1") || exit 1
shift
for pos in "$@"; do
    printf '%s\n' "${data:pos:8}"
done
```

In the `bounds` workload each iteration also checks `[[ $pos -lt ${#data} ]] || exit 1`. The runner checks each byte against independently generated IDs, verifies status and stderr, then sends timed output to `/dev/null`.

## Why it changed

The evaluator copied the whole variable for every substring and counted characters to find the requested range. In a separate Darwin `sample` profile of 8,192 reads from a 4 MiB table, 165 of 643 main-thread samples were in `_platform_memmove`. For an ordinary ASCII string and simple nonnegative decimal offsets the [expander](../vendor/brush-core/src/expansion.rs) now copies only the requested bytes. A [variable](../vendor/brush-core/src/variables.rs) remembers whether its value is ASCII until the next assignment, including an in-place append. The first check scans the input once. Length queries on ordinary strings use their stored byte length, preserving the evaluator’s existing definition.

Unicode slicing, indirect references, arrays, substitutions, expressions with side effects and alternative numeric bases use the general evaluator. No script or file contents are cached across invocations.

## Paired results

The [raw data](../bench/results/records.csv) comes from the M4 MacBook Air described in the [README](benchmarks.md#m4-benchmarks), December 25, 2026. Both binaries are universal releases running on Apple Silicon. Each row uses five shuffled, interleaved rounds after preflight and one warm-up, including process startup. The `compare` control is [5c50502](https://github.com/JudeMurphy/JBash/tree/5c505027962a0b9c0c9240e1502bb88bd6b66bff). Ratios divide the control median by the JBash median before rounding.

| Records or control | Control ms | JBash ms | Speedup |
| --- | ---: | ---: | ---: |
| 128 | 3.49 | 2.77 | 1.26× |
| 1,024 | 34.35 | 5.49 | 6.26× |
| 4,096 | 453.23 | 13.91 | 32.58× |
| 8,192 | 1,778.96 | 24.31 | 73.18× |
| 16,384 | 7,289.67 | 45.01 | 161.96× |
| 1,024 + length check | 42.69 | 7.00 | 6.10× |
| 4,096 + length check | 561.86 | 18.87 | 29.77× |
| Print literal | 1.60 | 1.58 | 1.02× |
| Print 8,192 paths | 2.26 | 2.29 | 0.99× |
| Format 4,096 pairs | 2.19 | 2.22 | 0.99× |
| Extract 1,024 names | 10.08 | 10.11 | 1.00× |
| Search 32,768 lines with `case` | 6.62 | 6.55 | 1.01× |
| Search 32,768 lines with `[[ ]]` | 6.72 | 6.87 | 0.98× |
| Build an 8 MiB string | 10.39 | 10.62 | 0.98× |
| Build an 8 MiB array entry | 11.33 | 11.66 | 0.97× |
| Agent script | 6.76 | 6.64 | 1.02× |

The 16,384-row case extracted eight characters from each record in an 8 MiB manifest. It finished in **45.01 ms** versus 7,289.67 ms (**161.96×**). The nine other controls ranged from 0.97× to 1.02×. The largest slowdown was on the 8 MiB array append. These small changes warrant repeat measurements before drawing conclusions.

The [GNU Bash comparison](https://github.com/JudeMurphy/JBash/blob/fc694ec421fcb4bfd703ec249dbe6387b4ed3da5/bench/results/records-gnu.csv) uses a separate set of five interleaved rounds. In a larger pilot, GNU Bash 5.3.20 exceeded the 10-second preflight deadline on `records-4096`. No GNU Bash ratio is reported at that size.

## Reproduce

Build `5c50502` in another checkout with `./scripts/release.sh`. Set `CONTROL` to the absolute path of that checkout’s `target/universal/jbash`. Run the following in the current checkout.

```sh
./scripts/release.sh
cargo build --release --locked --example bench
export JBASH=target/universal/jbash
target/release/examples/bench \
  --shells jbash compare --compare "$CONTROL" --sessions 1 --repeats 5 \
  --cases records-128 records-1024 records-4096 records-8192 records-16384 \
  bounds-1024 bounds-4096 warm-print print-8192 pairs-8192 names-large \
  log-large test-log-large concat-8192 append-assoc-8192 agent >target/records.csv
target/release/examples/bench \
  --shells jbash gnu-bash --sessions 1 --repeats 5 \
  --cases records-128 records-1024 bounds-1024 >target/records-gnu.csv
```
