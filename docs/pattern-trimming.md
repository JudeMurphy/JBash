# Trimming a diagnostic block

This experiment used [build 54399af](https://github.com/JudeMurphy/JBash/tree/54399afbccc5e7400f305a55cfff255889cc3e2c). See [current measurements](benchmarks.md#trimming-build-output).

The [benchmark](../bench/cases.rs) writes a deterministic build transcript. For a leading block the script reads the file once, removes the shortest prefix between two markers including the markers, and prints the remaining build status.

```sh
report=$(<"$1") || exit 1
printf '%s' "${report#BEGIN_DIAGNOSTICS*END_DIAGNOSTICS}"
```

The multi-star case requires an intermediate `SUMMARY` marker. The suffix case places the status first and uses `%` to remove trailing diagnostics. Each script runs in a fresh shell with the same manifest for all binaries. Before timing, the Rust runner compares the exact output including its newline, empty stderr and successful exit. Timed output goes to `/dev/null`.

## Algorithm

The general matcher tests a regular expression at successive character boundaries. For a long multiline block, scanning each candidate prefix can revisit much of the same input. Darwin `sample` on a separate run showed a tight loop in the stripped executable. The growth in the paired control column below is consistent with repeated scanning.

The [new matcher](../vendor/brush-core/src/patterns.rs) recognizes supported literal pieces separated by unquoted stars. It verifies the anchored end, then searches for each interior piece in order without overlapping earlier matches. Taking each earliest possible match leaves the most text available for the rest of the pattern. Only the final search needs to choose the first or last occurrence. For suffix removal it traverses the text from the other end. Ambiguous quoting, bracket expressions, escapes, question marks and extended patterns still go through the general matcher.

## Paired measurements

Each shell had one warm-up and five timed runs on the [M4 MacBook Air](benchmarks.md#m4-benchmarks). The `compare` binary is the universal [fc694ec control](https://github.com/JudeMurphy/JBash/tree/fc694ec421fcb4bfd703ec249dbe6387b4ed3da5). The [first six rows](https://github.com/JudeMurphy/JBash/blob/54399afbccc5e7400f305a55cfff255889cc3e2c/bench/results/trim.csv) include GNU Bash 5.3.20 in the same shuffled rounds. The [4,096-row case and ten other commands](../bench/results/trim-controls.csv) compare JBash builds. The full second group ran again because terminal cleanup overlapped the first run. Only the repeat contributes results. Ratios use unrounded medians.

| Workload | JBash ms | Control ms | Speedup |
| --- | ---: | ---: | ---: |
| Prefix, 64 rows | 2.53 | 4.80 | 1.90× |
| Prefix, 512 rows | 3.21 | 93.55 | 29.14× |
| Prefix, 1,024 rows | 3.75 | 296.22 | 79.05× |
| Prefix, 2,048 rows | 4.35 | 896.31 | 205.92× |
| Suffix, 1,024 rows | 2.64 | 3.17 | 1.20× |
| Two stars, 1,024 rows | 3.63 | 280.04 | 77.24× |
| Prefix, 4,096 rows | 4.91 | 2,840.84 | 578.74× |
| Print literal | 1.53 | 1.52 | 0.99× |
| Print 8,192 paths | 2.18 | 2.17 | 1.00× |
| Format 4,096 pairs | 2.13 | 2.13 | 1.00× |
| Extract 1,024 names | 9.99 | 9.92 | 0.99× |
| Search 32,768 lines with `case` | 6.52 | 6.73 | 1.03× |
| Search 32,768 lines with `[[ ]]` | 6.95 | 6.48 | 0.93× |
| Build an 8 MiB string | 10.41 | 10.44 | 1.00× |
| Build an 8 MiB array entry | 11.00 | 11.13 | 1.01× |
| Read 16,384 records | 44.38 | 44.50 | 1.00× |
| Agent script | 6.42 | 6.41 | 1.00× |

On 4,096 rows the control took **578.74×** as long. The ten other checks ranged from 0.93× to 1.03×. The `[[ ]]` search slowed from 6.48 to 6.95 ms in these five trials. The agent script changed from 6.41 to 6.42 ms.

## Reproduce

Build `fc694ec` with `./scripts/release.sh` in a separate checkout. Set `CONTROL` to that checkout’s absolute `target/universal/jbash` path and provide GNU Bash 5.3.20 at `target/oracle/bash53` in the current checkout.

```sh
./scripts/release.sh
cargo build --release --locked --example bench
export JBASH=target/universal/jbash
target/release/examples/bench \
  --shells jbash compare gnu-bash --compare "$CONTROL" --sessions 1 --repeats 5 \
  --cases trim-64 trim-512 trim-1024 trim-2048 trim-tail-1024 trim-multi-1024 >target/trim.csv
target/release/examples/bench \
  --shells jbash compare --compare "$CONTROL" --sessions 1 --repeats 5 \
  --cases trim-4096 warm-print print-8192 pairs-8192 names-large log-large test-log-large \
  concat-8192 append-assoc-8192 records-16384 agent >target/trim-controls.csv
```
