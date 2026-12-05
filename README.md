# Embedded scripting benchmarks for Rust

The suite compares embedded runtimes on checked workloads and grades scripts written by agents against the same task specs and Rust oracles. Each adapter has its own Cargo manifest and release binary. Rust embeds the engine in-process for timing, with a separate worker process per correctness case.

[Benchmark results](#benchmark-results)

## Run it

Use a recent Rust toolchain and a C compiler. Each adapter builds independently with its checked-in Cargo.lock. Select a specific engine when benchmarking or grading. Steel, Guile, Chez, Stak, and Bob's Scheme share the Scheme workload files. Lua 5.4 and LuaJIT share the Lua adapter and workload files.

```sh
./script-bench lua bench
./script-bench all bench --samples 5 --warmup-batches 16
./script-bench scheme-engines bench --samples 5 --warmup-batches 16
./script-bench lua-engines bench --samples 25 --warmup-batches 16
./script-bench stak bench --samples 5 --warmup-batches 16
./script-bench bobs-scheme bench --json
./script-bench rune bench --json
./script-bench quickjs bench --workload dispatch --json

mkdir -p results
./script-bench all bench --json > results/performance.jsonl
```

The group commands run sequentially, emit one JSON object per successful engine with `--json`, and return a failing status if any engine fails. JSON identifies the implementation with `adapter` and the language with `engine`. The old `scheme` selector is an alias for `steel`. Record the CPU, Rust version, release settings, and lockfiles alongside comparative results. Repeat on an otherwise idle machine and vary the engine order when comparing small differences.

### Scheme build dependencies

Guile needs the Guile 3.0 development files discoverable through `pkg-config guile-3.0`.

Chez needs a machine directory containing `scheme.h`, `libkernel.a`, `petite.boot`, and `scheme.boot` from one build. Set `CHEZ_SCHEME_DIR` to that directory or put the four files in `target/chez`. The executable loads the boot files from that directory at runtime. The default links against system zlib and LZ4. Set `CHEZ_LINK_LIBS` to the space-separated library names required by a differently configured Chez build.

With the [Chez Scheme release tarball](https://github.com/cisco/ChezScheme/releases/tag/v10.4.1) extracted, build the kernel with system zlib and LZ4 development files installed. From the extracted source directory on x86-64 Linux:

```sh
./configure --as-is --threads --disable-x11 --disable-curses ZLIB=-lz LZ4=-llz4
make -j8
```

Use the resulting `ta6le/boot/ta6le` directory as `CHEZ_SCHEME_DIR`. The machine directory name differs on other architectures.

Bob's Scheme uses a pinned Git dependency and requires no native dependencies of its own. Cargo fetches the source on the first build. [Bob's Scheme source at the benchmarked revision](https://github.com/bobisme/scheme/tree/dce39461e999494651b6b370093a8482e60afaae)

## Performance workloads

| Workload | Work per invocation | What it exercises |
| --- | --- | --- |
| `dispatch` | Return input + 1 | Rust-to-script call and integer result, with an empty native sequence argument |
| `arithmetic` | 20,000 updates to a modular accumulator | Loop, multiply, add, remainder |
| `histogram` | Marshal 8,192 integers, count into 64 buckets, sum squared counts | Rust-to-script input conversion, iteration, indexed mutation |
| `host-calls` | 4,096 calls to the same Rust function and sum the results | Script-to-Rust callback throughput, including the common callback's arithmetic and trace-disabled check |

Cold latency covers fresh engine creation, host registration, script parsing and loading, and the first call. It excludes engine teardown and process creation. For most adapters, one untimed cold call primes process-wide initialization before timing fresh runtimes. Guile and Chez have process-global runtimes, so their timer runs inside a fresh process for each cold sample. JSON records this distinction in `cold_isolation`.

Warm latency batches repeated calls on one loaded engine after three untimed batches by default. Use the same higher `--warmup-batches` count across engines to give JITs time to compile. Each call creates its native input sequence and extracts an integer result. Starlark looks up the rooted entry in its module each time to allow GC. JSON includes min, median, nearest-rank p95, sample values, batch size, and the checked checksum. The warm p95 is over batch averages. The workloads keep normal runtime and collection behavior enabled.

These timings characterize the selected engine and Rust adapter together. Compare arithmetic, dispatch, and data-heavy results individually. Use the dispatch row for the least work inside the script and the arithmetic row for the most direct interpreter comparison.

Stak compiles the submitted source in-process for each cold load. Warm calls resume the same loaded VM through Scheme primitives for receiving arguments and returning results, so those timings include the two bridge crossings. The adapter uses a 262,144-value runtime heap and the published compiler's default allocation settings.

## Dependency footprint

```sh
./script-bench all footprint
./script-bench scheme-engines footprint --json
mkdir -p results
./script-bench all footprint --json > results/footprint.jsonl
```

The footprint command uses Python 3 and Linux's `ldd`. It resolves the locked Cargo graph for the host and builds the same release executable used by the benchmarks.

| Metric | Meaning |
| --- | --- |
| Normal and build-only packages | Unique resolved package versions reachable from the adapter's normal dependencies or only through build dependencies. Packages reachable from the common harness or its error library are subtracted within that adapter's lockfile. Normal edges can include proc macros. |
| Crate archives | Compressed size of the cached `.crate` files for those packages. JSON lists any missing archives. Vendored C sources are included when shipped in those crates. |
| Release executable | Actual on-disk bytes of the release binary, including the common harness and any statically linked code. |
| Runtime data and shared libraries | Chez boot files or the installed Guile 3.0 support tree, plus a separate total for the shared libraries resolved by `ldd`. System libraries can be shared by multiple adapters. |
| Adapter lines | Nonblank Rust and C integration source lines, including build scripts and shared adapter files. JSON also lists the external build assets measured for Guile and Chez. |

Keep the columns separate when comparing integration cost. Archive bytes describe downloads, while executable and runtime files describe deployment. The library totals describe files present on this machine and do not measure memory use.

## Benchmark results

The eleven-engine refresh ran on December 4, 2026. It used Rust 1.100.0 release builds on an AMD Ryzen Threadripper 9970X, pinned to logical CPU 17. Ten engines ran in three rotated rounds with 12 samples per workload and mode and 16 warmup batches. Stak ran on the same CPU with one round, five samples per workload and mode, and 16 warmup batches. Guile and Chez used fresh processes for cold samples. The other adapters used fresh runtime instances after one untimed priming call.

Each timing cell is the **median / p95** per invocation. Both statistics are medians of the corresponding per-round values. With five or 12 samples, each round's nearest-rank p95 is its largest sample. The workloads returned checksums of 38 for dispatch, 38,958 for arithmetic, 1,060,374 for histogram, and 204,875 for host calls.

Bob's Scheme had the lowest reported median and p95 in all eight workload and mode combinations. Warm histogram was the closest comparison. Bob's Scheme and LuaJIT had medians of 30.72 µs and 33.80 µs, and their round-median ranges overlapped.

Rune 0.14.2 was measured in a December 5 UTC follow-up on the same CPU and toolchain, with three rotated rounds at 12 samples and 16 warmup batches. The follow-up reran Rhai and Bob's Scheme alongside Rune. Rune had lower warm medians than Rhai on all four workloads and higher cold medians. The tables retain the eleven-engine refresh values for the other adapters. [Matched follow-up results](benchmarks/20261205T024500Z/summary.json)

### Cold timing

All columns are in microseconds and include initialization, source load, and the first invocation.

| Adapter | Dispatch (µs) | Arithmetic (µs) | Histogram (µs) | Host calls (µs) |
| --- | ---: | ---: | ---: | ---: |
| Lua 5.4 | 22.70 / 36.95 | 125.07 / 139.75 | 204.47 / 240.85 | 172.48 / 198.66 |
| LuaJIT | 23.79 / 30.87 | 142.25 / 159.56 | 80.94 / 102.52 | 210.73 / 224.90 |
| Steel | 69,973.05 / 71,099.05 | 73,926.40 / 75,823.26 | 73,242.65 / 74,388.19 | 73,805.02 / 74,823.23 |
| Guile | 25,631.29 / 27,170.99 | 29,631.57 / 30,781.12 | 45,525.89 / 49,486.49 | 31,243.99 / 31,999.13 |
| Chez | 30,906.68 / 32,212.55 | 31,773.47 / 32,672.91 | 31,752.88 / 33,548.56 | 30,930.51 / 31,976.07 |
| Stak | 2,387,828.97 / 2,493,249.17 | 2,530,208.85 / 2,568,622.89 | 2,464,616.27 / 2,498,686.11 | 2,386,109.25 / 2,411,886.41 |
| Bob's Scheme | 1.39 / 2.78 | 55.44 / 78.39 | 46.11 / 55.38 | 23.35 / 28.18 |
| Starlark | 5.70 / 25.06 | 341.49 / 355.20 | 154.10 / 162.78 | 105.82 / 116.83 |
| Wren | 191.34 / 233.89 | 732.50 / 758.15 | 569.47 / 605.89 | 333.53 / 357.26 |
| QuickJS | 54.05 / 75.64 | 341.65 / 379.89 | 329.52 / 357.61 | 415.21 / 425.47 |
| Rhai | 92.90 / 153.84 | 3,448.47 / 3,623.00 | 1,664.90 / 1,762.27 | 737.20 / 831.86 |
| Rune | 2,455.38 / 2,784.23 | 4,880.05 / 5,217.59 | 3,912.42 / 4,808.72 | 2,370.05 / 3,398.88 |

### Warm timing

| Adapter | Dispatch (ns) | Arithmetic (µs) | Histogram (µs) | Host calls (µs) |
| --- | ---: | ---: | ---: | ---: |
| Lua 5.4 | 77.10 / 93.12 | 92.60 / 104.70 | 182.56 / 188.82 | 156.91 / 158.27 |
| LuaJIT | 80.29 / 84.57 | 111.45 / 113.97 | 33.80 / 37.08 | 187.87 / 191.26 |
| Steel | 104.98 / 107.03 | 2,241.33 / 2,277.66 | 1,262.18 / 1,273.44 | 316.65 / 318.29 |
| Guile | 115.02 / 118.22 | 158.91 / 159.76 | 89.48 / 475.07 | 33.58 / 39.83 |
| Chez | 73.45 / 82.61 | 92.79 / 93.18 | 50.48 / 56.40 | 27.43 / 28.39 |
| Stak | 118.00 / 122.03 | 5,950.52 / 5,981.31 | 12,219.60 / 12,391.60 | 773.50 / 774.07 |
| Bob's Scheme | 19.78 / 20.40 | 54.83 / 55.99 | 30.72 / 35.23 | 18.04 / 19.19 |
| Starlark | 31.81 / 33.80 | 320.34 / 331.44 | 145.21 / 179.87 | 101.47 / 155.42 |
| Wren | 36.99 / 39.65 | 562.68 / 595.09 | 392.44 / 400.60 | 131.76 / 135.15 |
| QuickJS | 121.06 / 140.45 | 286.33 / 291.61 | 237.31 / 240.96 | 355.43 / 371.61 |
| Rhai | 187.54 / 189.99 | 3,371.02 / 3,411.19 | 1,522.57 / 1,531.34 | 640.78 / 659.13 |
| Rune | 107.34 / 114.26 | 1,731.73 / 1,932.66 | 1,559.48 / 1,597.01 | 444.72 / 457.28 |

### Build and deployment footprint

Sizes are in MiB. The executable includes the common harness. Shared libraries are summed per adapter and may be shared on disk. Guile's data column measures the installed support tree.
These measurements come from the eleven-engine refresh and the Rune follow-up. They include the transfer-ledger bindings. Bob's Scheme is fetched from Git, so its dependency has no registry archive size.

| Adapter | Normal / build-only packages | Crate archives | Executable | Runtime data | Shared libraries (count / MiB) | External build files | Adapter lines |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Lua 5.4 | 12 / 8 | 3.00 | 2.16 | 0.00 | 4 / 3.75 | 0.00 | 86 |
| LuaJIT | 12 / 8 | 3.00 | 2.43 | 0.00 | 4 / 3.75 | 0.00 | 87 |
| Steel | 110 / 2 | 6.70 | 9.17 | 0.00 | 4 / 3.75 | 0.00 | 66 |
| Guile | 0 / 4 | 0.22 | 1.64 | 51.95 | 10 / 7.91 | 0.42 | 263 |
| Chez | 0 / 3 | 0.20 | 2.46 | 3.12 | 6 / 4.02 | 1.17 | 301 |
| Stak | 21 / 0 | 0.81 | 1.92 | 0.00 | 3 / 2.54 | 0.00 | 200 |
| Bob's Scheme | 1 / 0 | Git | 2.70 | 0.00 | 4 / 3.75 | 0.00 | 46 |
| Starlark | 132 / 8 | 9.57 | 14.41 | 0.00 | 4 / 3.75 | 0.00 | 81 |
| Wren | 1 / 3 | 0.31 | 1.79 | 0.00 | 4 / 3.75 | 0.00 | 238 |
| QuickJS | 8 / 3 | 2.73 | 3.07 | 0.00 | 4 / 3.75 | 0.00 | 91 |
| Rhai | 17 / 2 | 1.59 | 6.55 | 0.00 | 4 / 3.75 | 0.00 | 76 |
| Rune | 34 / 2 | 5.00 | 9.20 | 0.00 | 4 / 3.75 | 0.00 | 81 |

### Correctness

In the starter run, reference submissions passed all **930 checks** across the ten original adapters. Each adapter passed 12 public and 81 held-back cases across the three tasks.

Rune's reference scripts passed all **124 checks** across the four tasks, including the callback traces. [Rune reference grades](benchmarks/20261205T024500Z/reference-scores.jsonl)

#### Agent first attempts

The original starter runs used **180 fresh sessions**, ten per task and language. Each session receives the task, host ABI, and four public examples. We disable agent tools and grade the first response in a separate sandbox. A submission passes if all 27 held-back cases pass, including the callback contract on Host filter. The runner unwraps a single enclosing Markdown code fence when present.

##### GPT-6-Luna

On December 2, 2026, Codex CLI 0.173.0 ran GPT-6-Luna at medium reasoning effort. All 180 sessions returned a submission with zero transport retries. One response arrived inside a Markdown fence.

| Adapter | Inventory | Moving window | Host filter | Fully correct |
| --- | ---: | ---: | ---: | ---: |
| Lua 5.4 | 10/10 | 10/10 | 10/10 | **30/30** |
| LuaJIT | 10/10 | 10/10 | 10/10 | **30/30** |
| Steel | 10/10 | 3/10 | 7/10 | 20/30 |
| Guile | 10/10 | 3/10 | 7/10 | 20/30 |
| Chez | 10/10 | 3/10 | 7/10 | 20/30 |
| Stak | 10/10 | 3/10 | 7/10 | 20/30 |
| Starlark | 8/10 | 10/10 | 10/10 | 28/30 |
| Wren | 10/10 | 10/10 | 10/10 | **30/30** |
| QuickJS | 10/10 | 10/10 | 10/10 | **30/30** |
| Rhai | 10/10 | 10/10 | 7/10 | 27/30 |

Lua and Scheme each used one portable submission per trial across their engines. The Lua family passed 30/30, and the Scheme family passed 20/30. Each engine within a family agreed on which submissions passed. Across all 300 engine grades, 7,045 of 8,100 cases passed. The grader recorded 702 load errors, 262 wrong results, 84 runtime errors, and seven callback mismatches. Those case counts include repeated failures when a single script cannot load.

Six Scheme submissions had unbalanced parentheses, and four had sliding-window logic errors. Both Starlark failures used Python-style chained comparisons. Two Rhai submissions looked up the first occurrence of each item, and one reversed the item and index in its loop binding. The three perfect language scores reached the ceiling of this three-task sample.

Median `codex exec` wall time was 5.282 seconds per submission at ten concurrent sessions. The CLI reported 2,547,412 input tokens, including 1,850,112 cached tokens, and 18,158 output tokens. The archive includes exact prompts, event logs, scripts, and all case outcomes.

##### Claude Haiku 5.5

On December 2, 2026, Claude Code 2.1.334 resolved `--model haiku` to `claude-haiku-5-5`. The run used Claude Code's default effort and the same prompts, schedule, and grader binaries as Luna. All 180 sessions returned a submission with zero transport retries. The runner unwrapped 169 fenced responses.

| Adapter | Inventory | Moving window | Host filter | Fully correct |
| --- | ---: | ---: | ---: | ---: |
| Lua 5.4 | 9/10 | 10/10 | 10/10 | 29/30 |
| LuaJIT | 9/10 | 10/10 | 10/10 | 29/30 |
| Steel | 10/10 | 9/10 | 10/10 | 29/30 |
| Guile | 10/10 | 10/10 | 10/10 | **30/30** |
| Chez | 10/10 | 10/10 | 10/10 | **30/30** |
| Stak | 10/10 | 10/10 | 10/10 | **30/30** |
| Starlark | 10/10 | 6/10 | 10/10 | 26/30 |
| Wren | 10/10 | 10/10 | 10/10 | **30/30** |
| QuickJS | 10/10 | 10/10 | 10/10 | **30/30** |
| Rhai | 9/10 | 9/10 | 10/10 | 28/30 |

Both portable families passed 29/30. Three Scheme engines passed every submission. Steel hit a result-conversion error on seven cases of one script that explicitly wrapped the sum to 32 bits. Both Lua engines failed on the same inventory submission, which called the unavailable `math.mod`. Four Starlark scripts used Python's `sum()`, which the tested dialect did not supply. The two Rhai failures were syntax errors involving `as i32` and `let mut`.

Across all 300 engine grades, 7,877 of 8,100 cases passed. The grader recorded 162 load errors and 61 runtime errors. Median `claude --print` wall time was 5.338 seconds per submission at ten concurrent sessions. The CLI reported 611,935 input tokens across uncached, cache-write, and cache-read usage, and 141,865 output tokens, including 114,896 thinking tokens.

Wren and QuickJS passed all 60 attempts across the two runs. Scheme's portable score rose from 20/30 with Luna to 29/30 with Haiku. The comparison covers two model and CLI configurations on the same three tasks.

#### One repair with public feedback

We replayed the 23 failed first attempts in fresh sessions with the same model and CLI settings. Each prompt included the original task, the submitted source, and the results of running its four public examples on every applicable engine. The held-back suite graded one revised response. Family results require the revision to pass on every engine in that family.

| Language | Luna recovered / tried | Luna correct after up to one repair | Haiku recovered / tried | Haiku correct after up to one repair |
| --- | ---: | ---: | ---: | ---: |
| Lua | 0 / 0 | 30/30 | 1 / 1 | 30/30 |
| Scheme | 6 / 10 | 26/30 | 1 / 1 | 30/30 |
| Starlark | 2 / 2 | 30/30 | 4 / 4 | 30/30 |
| Wren | 0 / 0 | 30/30 | 0 / 0 | 30/30 |
| JavaScript (QuickJS) | 0 / 0 | 30/30 | 0 / 0 | 30/30 |
| Rhai | 2 / 3 | 29/30 | 2 / 2 | 30/30 |
| **Total** | **10 / 15** | **175/180** | **8 / 8** | **180/180** |

All six Starlark failures recovered. Four Luna Scheme moving-window submissions and one Luna Rhai host-filter submission still failed after the repair. Three of the four Scheme revisions failed to load on every Scheme engine.

#### Transfer ledger first attempts

Each model wrote ten scripts per language, for 120 new submissions and 200 engine grades. We kept the same model settings and first-response protocol. Each adapter's reference script passed four public and 27 held-back cases, for 310 control checks. A held-back mutation check delayed audit calls while preserving the numeric answer, and the grader rejected its callback order on 23 of 27 cases.

| Adapter | GPT-6-Luna | Claude Haiku 5.5 |
| --- | ---: | ---: |
| Lua 5.4 | 8/10 | **10/10** |
| LuaJIT | 8/10 | **10/10** |
| Steel | 1/10 | 8/10 |
| Guile | 1/10 | 9/10 |
| Chez | 1/10 | 9/10 |
| Stak | 1/10 | 9/10 |
| Starlark | **10/10** | 9/10 |
| Wren | 9/10 | **10/10** |
| QuickJS | **10/10** | **10/10** |
| Rhai | **10/10** | **10/10** |

The portable Lua scores were 8/10 for Luna and 10/10 for Haiku. Portable Scheme scored 1/10 for Luna and 8/10 for Haiku. All nine Luna Scheme misses had unclosed parentheses. One Haiku Scheme script had an extra closing parenthesis, and another produced wrong answers on Steel when wrapping its result to 32 bits.

Both Luna Lua misses used a local entry function. The Luna Wren miss used the exclusive range `1...n` in the final tally and skipped the last account. Haiku's Starlark miss used the Python exponentiation operator `**`. Across the starter and ledger tasks, QuickJS has passed 80/80 first attempts and Wren has passed 79/80.

##### Luna reasoning effort check

Codex reported zero reasoning tokens for all ten medium-effort Scheme ledger attempts. We reran the same prompt and graders in nine fresh sessions to check whether raising the setting changed the reported usage and the pass rate.

| Requested effort | Reported reasoning tokens per attempt | Fully correct on all four Scheme engines |
| --- | --- | ---: |
| Medium | 0, 0, 0 | 0/3 |
| High | 172, 176, 181 | 0/3 |
| Max | 495, 455, 534 | 0/3 |

Eight submissions failed to parse. The remaining max-effort submission had balanced parentheses and returned no integer on nonempty input because it put the event handler in the wrong branch. All 36 engine grades failed all 27 held-back cases. These are three diagnostic trials per setting.

##### Terra on the Scheme ledger

GPT-6.1 Terra passed **10/10** first attempts across Steel, Guile, Chez, and Stak, compared with Luna's **1/10** at medium effort. The Terra run used the same Codex CLI version, prompt, effort setting, grader binaries, and held-back cases. All 1,080 checks passed. Five of the ten Terra submissions reported zero reasoning tokens. The other five reported between 15 and 28. All ten used a nested recursive solution and balanced their parentheses.

##### Bob's Scheme replay

Bob's Scheme passed all 31 public and held-back transfer-ledger reference checks. It also passed **77 of 110** archived Scheme submissions when graded against the original held-back cases. All **75** submissions that had passed on the original four engines also passed on Bob's Scheme. No new model responses were generated for this replay.

| Archived run | Bob's Scheme | Portable across all five engines |
| --- | ---: | ---: |
| Luna starter tasks | 20/30 | 20/30 |
| Haiku starter tasks | 30/30 | 29/30 |
| Scheme repairs | 7/11 | 7/11 |
| Luna transfer ledger | 1/10 | 1/10 |
| Haiku transfer ledger | 9/10 | 8/10 |
| Luna effort check | 0/9 | 0/9 |
| Terra transfer ledger | 10/10 | 10/10 |

### Archived records

Published CLI transcripts use anonymized session identifiers and local paths. They preserve the prompts, model responses, token counts, and grades. Account rate-limit events and local CLI metadata are omitted.

- **Rune follow-up.** [Run settings](benchmarks/20261205T024500Z/metadata.json), [timing samples](benchmarks/20261205T024500Z/performance.jsonl), [timing summary](benchmarks/20261205T024500Z/summary.json), [footprint report](benchmarks/20261205T024500Z/footprint.jsonl), and [reference grades](benchmarks/20261205T024500Z/reference-scores.jsonl).
- **Eleven-engine refresh and Bob's Scheme replay.** [Run settings](benchmarks/20261204T202400Z/metadata.json), [timing samples](benchmarks/20261204T202400Z/performance.jsonl), [timing summary](benchmarks/20261204T202400Z/summary.json), [footprint reports](benchmarks/20261204T202400Z/footprint.jsonl), [ledger reference grades](benchmarks/20261204T202400Z/reference-scores.jsonl), [replay grades](benchmarks/20261204T202400Z/scheme-replay-scores.jsonl), and [replay summary](benchmarks/20261204T202400Z/scheme-replay-summary.json).
- **GPT-6.1 Terra Scheme ledger.** [Settings and prompt](benchmarks/20261203T004100Z/metadata.json), [raw responses and token usage](benchmarks/20261203T004100Z/responses.jsonl), [case grades](benchmarks/20261203T004100Z/scores.jsonl), and [summary](benchmarks/20261203T004100Z/summary.json).
- **Luna reasoning effort check.** [Settings and prompt](benchmarks/20261203T003500Z/metadata.json), [raw responses and token usage](benchmarks/20261203T003500Z/responses.jsonl), [case grades](benchmarks/20261203T003500Z/scores.jsonl), and [summary](benchmarks/20261203T003500Z/summary.json).
- **Transfer ledger.** [Comparison and failures](benchmarks/20261202T211600Z/summary.json), [reference grades](benchmarks/20261202T211600Z/reference-scores.jsonl), [Luna settings](benchmarks/20261202T211600Z/luna/metadata.json), [Luna responses](benchmarks/20261202T211600Z/luna/responses.jsonl), [Luna grades](benchmarks/20261202T211600Z/luna/scores.jsonl), [Haiku settings](benchmarks/20261202T211600Z/haiku/metadata.json), [Haiku responses](benchmarks/20261202T211600Z/haiku/responses.jsonl), and [Haiku grades](benchmarks/20261202T211600Z/haiku/scores.jsonl).
- **One repair.** [Run settings](benchmarks/20261202T211100Z/metadata.json), [public feedback and exact repair prompts](benchmarks/20261202T211100Z/public-feedback.jsonl), [raw responses](benchmarks/20261202T211100Z/responses.jsonl), [held-back grades](benchmarks/20261202T211100Z/scores.jsonl), and [summary](benchmarks/20261202T211100Z/summary.json).
- **Claude Haiku 5.5 first attempts.** [Run settings and prompts](benchmarks/20261202T205200Z/metadata.json), [raw responses and CLI events](benchmarks/20261202T205200Z/responses.jsonl), [all case grades](benchmarks/20261202T205200Z/scores.jsonl), and [summary and failure breakdown](benchmarks/20261202T205200Z/summary.json).
- **GPT-6-Luna first attempts.** [Run settings and prompts](benchmarks/20261202T203100Z/metadata.json), [raw responses and CLI events](benchmarks/20261202T203100Z/responses.jsonl), [all case grades](benchmarks/20261202T203100Z/scores.jsonl), and [summary and failure breakdown](benchmarks/20261202T203100Z/summary.json).
- **Stak follow-up.** [Run metadata](benchmarks/20261202T202002Z/metadata.json), [all timing samples and statistics](benchmarks/20261202T202002Z/performance.jsonl), [footprint report](benchmarks/20261202T202002Z/footprint.jsonl), and [reference grading records](benchmarks/20261202T202002Z/reference-scores.jsonl).
- **Nine-engine run.** [Run metadata](benchmarks/20261202T195515Z/metadata.json), [timing summary and round ranges](benchmarks/20261202T195515Z/summary.json), [all timing samples](benchmarks/20261202T195515Z/performance.jsonl), [full footprint reports](benchmarks/20261202T195515Z/footprint.jsonl), and [reference grading records](benchmarks/20261202T195515Z/reference-scores.jsonl).
- **Earlier six-engine run.** [Run metadata](benchmarks/20261202T192739Z/metadata.json), [timing summary and round ranges](benchmarks/20261202T192739Z/summary.json), and [all timing samples](benchmarks/20261202T192739Z/performance.jsonl).

When updating results, refresh the tables and link the matching raw records. Keep earlier runs in the archive so changes in engine versions or measurement settings are visible.

## Agent correctness

```sh
./script-bench starlark prompt inventory
./script-bench lua prompt moving-window
./script-bench wren prompt host-filter

./script-bench lua score moving-window submission.lua --public
./script-bench lua score moving-window submission.lua --json

./script-bench scheme-engines prompt inventory
./script-bench scheme-engines score inventory submission.scm --json
./script-bench lua-engines prompt host-filter
./script-bench lua-engines score host-filter submission.lua --json
./script-bench wren score transfer-ledger workloads/wren/transfer-ledger.wren --json
```

| Task | What is checked |
| --- | --- |
| `inventory` | Ordered state transitions, rejected changes and exact capacity boundaries |
| `moving-window` | Sequence indexing, all-negative input, exact-width and short input |
| `host-filter` | Result plus exact callback arguments, count, and order, including the zero-based index |
| `transfer-ledger` | Three-integer event records, per-account state, authorization and audit callbacks, and exact callback order |

Each task has four public examples and 27 held-back cases with a fixed seed. Score reports distinguish script load failures, runtime failures, wrong results, incorrect callback traces, deadlines, and crashes. A run that produces a report exits successfully, and `all_passed` is the grading signal. The deadline defaults to three seconds per case and includes process launch and script load. Stak compiles each submission once in a separate worker with a 15-second deadline, then loads the compiled bytecode in a fresh process for each case. Workers inherit the host user's permissions, so run submissions you trust or use an externally isolated execution environment.

For a comparative run:

1. Generate each language/task prompt. Use the family prompt for Scheme and Lua. It gives each agent the same ABI and portable subset regardless of engine. Give the agent that text in a fresh session with no checkout access. The held-back fixtures live in this repo.
2. Hold the model/version, settings, tool access, and response budget fixed. Run at least 10 independent first attempts per task/language and rotate languages across trials. Save the raw responses and the extracted script without fixing its code.
3. Grade each first attempt with the default held-back suite. Family scoring takes one snapshot and grades it on each engine. Report **pass@1** as fully correct submissions divided by attempts, per task and engine. For portability, count a submission once and require every engine in the family to pass it. Record missing or unusable submissions as failures. Report counts alongside rates and report individual task results before pooling.
4. To measure repair, freeze the first submission and give every agent the same budget and access to public examples or public diagnostics. Score the revised submission against the same held-back suite. Keep the initial and repaired scores by trial.
5. Run an optional documentation-assisted condition with the same amount of access to each engine's official docs. Track wall time and tokens if your agent runner exposes them.

The first three tasks use flat integer sequences. Transfer ledger sends a nested sequence of records, maintains state across events, and verifies both callback names and their arguments in order. It treats host denial as a state transition that must leave both accounts unchanged.

With the release adapters built in `target/release`, the first-attempt runner uses `codex exec` or `claude --print` and grades scripts with `bwrap` and `prlimit` on Linux. It needs the Chez boot files at the path used to build that adapter. Use a new archive directory for each run.

```sh
python3 tools/agent-trials.py benchmarks/luna-run --model gpt-6-luna --jobs 10
python3 tools/agent-trials.py benchmarks/haiku-run --cli claude --model haiku --jobs 10
python3 tools/agent-trials.py benchmarks/luna-ledger --task transfer-ledger --model gpt-6-luna --jobs 5
python3 tools/agent-trials.py benchmarks/terra-scheme-ledger --language scheme-engines --task transfer-ledger --model gpt-6.1-terra --jobs 5
```

## Embedding notes

| Engine | Integration surface | Concurrency to investigate |
| --- | --- | --- |
| Lua 5.4 | Vendored C VM via `mlua`. Typed callbacks, Rust function handles, and a conversion API. [mlua](https://github.com/mlua-rs/mlua) | Independent VMs per worker. Check sharing with the optional `send` feature separately. |
| LuaJIT | Vendored LuaJIT 2.1 via `mlua`. Lua 5.1 language baseline with LuaJIT extensions. [mlua runtime features](https://github.com/mlua-rs/mlua) | Independent VMs per worker. Account for JIT warmup. |
| Steel Scheme | Rust VM with a standard prelude and `register_fn`. The adapter converts Rust data to Steel values. [Steel](https://github.com/mattwparas/steel) | Independent engine instances and the cost of the optional `sync` feature. |
| GNU Guile | C API with a fresh module and compiled procedure per script. [Guile manual](https://www.gnu.org/software/guile/manual/guile.pdf#page=85) | Runtime initialization is process-global. Threads entering Guile must register with the runtime. |
| Chez Scheme | C API with native compilation and a matching kernel and boot files. [Chez foreign interface](https://cisco.github.io/ChezScheme/csug/foreign.html) | Initialization is process-global. The suite uses a threaded kernel and calls it from one host thread. |
| Stak Scheme | Rust bytecode compiler and VM with explicit heap sizing and host primitives. [Stak Scheme](https://github.com/raviqqe/stak) | Independent VMs per worker. The adapter polls the VM on its host thread. |
| Bob's Scheme | Safe Rust bytecode VM with cached procedure handles, typed list and record calls, and direct Rust callbacks. [Bob's Scheme](https://github.com/bobisme/scheme) | Each VM owns its heap and environment. Multi-worker throughput is unmeasured. |
| Starlark | Rust parser and evaluator with heap-scoped values and macro-registered callbacks. [starlark-rust](https://docs.rs/starlark/latest/starlark/) | Evaluate in independent modules and investigate sharing frozen definitions. |
| Wren | Vendored C VM via `wrenlet-sys`. The adapter manages class and call handles, slots and foreign method registration directly. [wrenlet-sys](https://docs.rs/crate/wrenlet-sys/0.1.0) | Independent VMs per worker. Wren fibers are cooperative within a VM. [Wren fibers](https://wren.io/concurrency.html) |
| JavaScript | Vendored QuickJS via `rquickjs`. Rust holds the context for the whole batch and passes native JavaScript arrays. [rquickjs](https://docs.rs/rquickjs/0.15.0/rquickjs/) | Independent runtimes per worker. Within a runtime, context access is serialized. |
| Rhai | Rust-native engine with typed callback registration and reusable ASTs. [Rhai embedding guide](https://rhai.rs/book/engine/call-fn.html) | Independent engines per worker and the cost of the optional `sync` feature. |
| Rune | Rust bytecode VM with a reusable compiled unit, typed Rust callbacks, and dynamic vectors for input. [Rune](https://github.com/rune-rs/rune) | Independent VMs per worker. Multi-worker throughput is unmeasured. |

This suite times a single worker. Useful follow-up metrics are per-VM memory after loading, throughput with 1/2/4 independent VMs, and how much host code it takes to expose and validate a real typed API.
