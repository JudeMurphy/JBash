# Counting files while reporting progress

This experiment used [build 4fe4349](https://github.com/JudeMurphy/JBash/tree/4fe43494e6b2a87b99b2eec9062a7e7fa8c65570). See [current measurements](benchmarks.md#reporting-progress).

The [Rust runner](../bench/cases.rs) passes a list of source paths to each shell. This example prints the current item, total count and path.

```sh
files=("$@")
i=0
for p in "${files[@]}"; do
    printf '%s/%s: %s\n' "$((++i))" "${#files[@]}" "$p"
done
```

Three variations print the current queue size as files are appended, count distinct paths with an associative array, or count positional arguments with `${#@}`. The distinct-count input includes each path twice. The [preflight](../examples/bench.rs) checks every output byte against an independently generated report, verifies successful exit and requires empty stderr. Timed runs write to `/dev/null`.

## Why the loop speeds up

The general expansion path copies the array values into shell fields and collects indexed subscripts. Doing that for every progress line requires work proportional to the square of the number of files. A separate Darwin `sample` profile of a growing 8,192-file queue showed 155 samples in `_xzm_free` at the top of the stack, with allocation and zeroing also prominent.

The [evaluator](../vendor/brush-core/src/expansion.rs) now asks the live indexed array, associative array or argument list for its length. The lookup takes constant time and creates no list of fields. Sparse keys count once per stored element, including empty strings. Appends, overwrites, unsets, function calls and `shift` immediately affect the result. Indirection, dynamic values, namerefs and expressions that select a single array element still use the full evaluator.

## Paired measurements

The [progress runs](https://github.com/JudeMurphy/JBash/blob/4fe43494e6b2a87b99b2eec9062a7e7fa8c65570/bench/results/counts.csv) compared the universal binary with [control build 54399af](https://github.com/JudeMurphy/JBash/tree/54399afbccc5e7400f305a55cfff255889cc3e2c) and GNU Bash 5.3.20 on the [M4 MacBook Air](benchmarks.md#m4-benchmarks). A [separate control run](../bench/results/count-controls.csv) checked eleven other scripts. Each shell ran once to warm up, followed by five interleaved rounds with a fresh process per script. Ratios use unrounded median times.

| Workload | JBash ms | Control ms | Speedup |
| --- | ---: | ---: | ---: |
| 128 paths | 3.00 | 3.57 | 1.19× |
| 1,024 paths | 6.37 | 40.72 | 6.39× |
| 4,096 paths | 16.40 | 562.48 | 34.29× |
| 8,192 paths | 30.07 | 2,217.66 | 73.75× |
| 12,288 paths | 42.47 | 5,015.13 | 118.09× |
| Growing queue, 4,096 paths | 18.69 | 294.75 | 15.77× |
| Distinct count, 4,096 paths | 18.98 | 133.09 | 7.01× |
| Argument count, 4,096 paths | 16.28 | 514.95 | 31.63× |
| Trim 4,096 diagnostics | 2.44 | 2.45 | 1.01× |
| Print a literal | 1.56 | 1.54 | 0.99× |
| Print 8,192 paths | 2.21 | 2.19 | 1.00× |
| Format 4,096 pairs | 2.20 | 2.24 | 1.02× |
| Extract 1,024 names | 10.21 | 10.07 | 0.99× |
| Search 32,768 lines with `case` | 6.54 | 6.82 | 1.04× |
| Search 32,768 lines with `[[ ]]` | 6.57 | 6.60 | 1.00× |
| Build an 8 MiB string | 10.52 | 10.76 | 1.02× |
| Build an 8 MiB array entry | 11.07 | 11.07 | 1.00× |
| Read 16,384 records | 44.58 | 44.44 | 1.00× |
| Agent script | 6.65 | 6.84 | 1.03× |

With 12,288 paths, the measured gain was **118.09×** over JBash `54399af` and **1.22×** over GNU Bash. Peak resident memory reached 8.94 MiB for JBash, 9.50 MiB for the control and 14.86 MiB for GNU Bash. The eleven other scripts ranged from 0.99× to 1.04×. Printing a literal and extracting filenames were slightly slower in this run.

## Reproduce

Build `54399af` in a separate checkout with `./scripts/release.sh`. Set `CONTROL` to the absolute path of its `target/universal/jbash`. Provide GNU Bash 5.3.20 at `target/oracle/bash53` in the current checkout.

```sh
./scripts/release.sh
cargo build --locked --release --example bench
export JBASH=target/universal/jbash
target/release/examples/bench \
  --shells jbash compare gnu-bash --compare "$CONTROL" --sessions 1 --repeats 5 \
  --cases progress-128 progress-1024 progress-4096 progress-8192 progress-12288 \
  queue-4096 distinct-4096 argc-4096 >target/counts.csv
target/release/examples/bench \
  --shells jbash compare --compare "$CONTROL" --sessions 1 --repeats 5 \
  --cases trim-4096 warm-print print-8192 pairs-8192 names-large log-large \
  test-log-large concat-8192 append-assoc-8192 records-16384 agent >target/count-controls.csv
```
