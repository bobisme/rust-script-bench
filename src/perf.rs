use crate::{Engine, Input, Items, ScriptCall, host_value, print_json};
use anyhow::{Context, Result, ensure};
use clap::ValueEnum;
use serde::Serialize;
use std::{env, hint::black_box, process::Command, time::Instant};

#[derive(Clone, Copy, Debug, PartialEq, ValueEnum, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Workload {
    Dispatch,
    Arithmetic,
    Histogram,
    HostCalls,
}

impl Workload {
    fn case(self) -> (&'static str, Input, i32, u32, u32) {
        let (name, n, items, expected, batch, steps) = match self {
            Self::Dispatch => ("dispatch", 37, vec![], 38, 2000, 1),
            Self::Arithmetic => {
                let n = 20_000;
                let sum = (0..n).fold(0, |acc, i| (acc * 31 + i) % 65_521);
                ("arithmetic", n, vec![], sum, 8, n as u32)
            }
            Self::Histogram => {
                let n = 64;
                let items: Vec<_> = (0..8192).map(|i| (i * i + i / 17) % 257).collect();
                let mut counts = vec![0; n as usize];
                for &item in &items {
                    counts[(item % n) as usize] += 1;
                }
                let sum = counts.iter().map(|c| c * c).sum();
                let steps = items.len() as u32;
                ("histogram", n, items, sum, 8, steps)
            }
            Self::HostCalls => {
                let n = 4096;
                let sum = (0..n).map(|i| host_value(i, i)).sum();
                ("host-calls", n, vec![], sum, 8, n as u32)
            }
        };
        let input = Input {
            n,
            items: Items::Integers(items),
        };
        (name, input, expected, batch, steps)
    }
}

#[derive(Serialize)]
struct Benchmark {
    workload: &'static str,
    steps_per_call: u32,
    checksum: i32,
    cold: Timing,
    warm: Timing,
}

#[derive(Serialize)]
struct Timing {
    calls_per_sample: u32,
    min_ns_per_call: f64,
    median_ns_per_call: f64,
    p95_ns_per_call: f64,
    sample_ns_per_call: Vec<f64>,
}

impl Timing {
    fn new(samples: Vec<f64>, calls_per_sample: u32) -> Self {
        let mut sorted = samples.clone();
        sorted.sort_by(f64::total_cmp);
        let len = sorted.len();
        Self {
            calls_per_sample,
            min_ns_per_call: sorted[0],
            median_ns_per_call: (sorted[(len - 1) / 2] + sorted[len / 2]) / 2.0,
            p95_ns_per_call: sorted[(95 * len).div_ceil(100) - 1],
            sample_ns_per_call: samples,
        }
    }
}

#[derive(Serialize)]
struct Report {
    adapter: &'static str,
    engine: &'static str,
    runtime: &'static str,
    cold_isolation: &'static str,
    samples: u32,
    warmup_batches: u32,
    benchmarks: Vec<Benchmark>,
}

pub(crate) fn bench<E: Engine>(
    samples: u32,
    warmup_batches: u32,
    only: Option<Workload>,
    json: bool,
) -> Result<()> {
    let benchmarks = Workload::value_variants()
        .iter()
        .copied()
        .filter(|workload| only.is_none_or(|only| *workload == only))
        .map(|workload| {
            measure::<E>(workload, samples, warmup_batches).with_context(|| format!("{workload:?}"))
        })
        .collect::<Result<Vec<_>>>()?;
    let report = Report {
        adapter: E::ID,
        engine: E::NAME,
        runtime: E::RUNTIME,
        cold_isolation: if E::PROCESS_GLOBAL {
            "process"
        } else {
            "runtime"
        },
        samples,
        warmup_batches,
        benchmarks,
    };
    if json {
        return print_json(&report);
    }
    println!(
        "{} ({}) · {} samples per mode · cold samples use a fresh {}",
        report.engine, report.runtime, samples, report.cold_isolation
    );
    println!(
        "{:12} {:>15} {:>15} {:>15} {:>15}",
        "workload", "cold median ns", "cold p95 ns", "warm median ns", "warm p95 ns"
    );
    for bench in report.benchmarks {
        println!(
            "{:12} {:15.0} {:15.0} {:15.0} {:15.0}",
            bench.workload,
            bench.cold.median_ns_per_call,
            bench.cold.p95_ns_per_call,
            bench.warm.median_ns_per_call,
            bench.warm.p95_ns_per_call,
        );
    }
    Ok(())
}

pub(crate) fn cold_sample<E: Engine>(workload: Workload) -> Result<f64> {
    let (name, input, expected, _, _) = workload.case();
    time_first_call::<E>(E::workload(name), &input, expected)
}

fn time_first_call<E: Engine>(source: &str, input: &Input, expected: i32) -> Result<f64> {
    let start = Instant::now();
    E::with_script(source, false, |call| {
        let actual = call(black_box(input))?;
        let elapsed = start.elapsed();
        ensure!(actual == expected, "expected {expected}, got {actual}");
        Ok(elapsed.as_secs_f64() * 1e9)
    })
}

fn measure<E: Engine>(workload: Workload, samples: u32, warmup_batches: u32) -> Result<Benchmark> {
    let (name, input, expected, batch, steps) = workload.case();
    let source = E::workload(name);
    let cold = if E::PROCESS_GLOBAL {
        let executable = env::current_exe()?;
        (0..samples)
            .map(|_| {
                let output = Command::new(&executable)
                    .args(["cold-sample", name])
                    .output()?;
                ensure!(
                    output.status.success(),
                    "cold sample failed ({}): {}",
                    output.status,
                    String::from_utf8_lossy(&output.stderr).trim_end()
                );
                serde_json::from_slice(&output.stdout).context("decode cold sample")
            })
            .collect::<Result<Vec<_>>>()?
    } else {
        // Initialize any engine-wide lazy state before timing fresh instances.
        time_first_call::<E>(source, &input, expected)?;
        (0..samples)
            .map(|_| time_first_call::<E>(source, &input, expected))
            .collect::<Result<Vec<_>>>()?
    };
    let warm = E::with_script(source, false, |call| {
        for _ in 0..warmup_batches {
            measure_batch(call, &input, expected, batch)?;
        }
        (0..samples)
            .map(|_| measure_batch(call, &input, expected, batch))
            .collect()
    })?;
    Ok(Benchmark {
        workload: name,
        steps_per_call: steps,
        checksum: expected,
        cold: Timing::new(cold, 1),
        warm: Timing::new(warm, batch),
    })
}

fn measure_batch(
    call: &mut ScriptCall<'_>,
    input: &Input,
    expected: i32,
    batch: u32,
) -> Result<f64> {
    let mut checksum = 0i64;
    let mut actuals = Vec::with_capacity(batch as usize);
    let start = Instant::now();
    for _ in 0..batch {
        actuals.push(black_box(call(black_box(input))?));
    }
    let elapsed = start.elapsed();
    for actual in actuals {
        ensure!(actual == expected, "expected {expected}, got {actual}");
        checksum += i64::from(actual);
    }
    black_box(checksum);
    Ok(elapsed.as_secs_f64() * 1e9 / f64::from(batch))
}
