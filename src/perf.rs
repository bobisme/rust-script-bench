use crate::{
    Engine, HostApi, Input, Items, Output, ScriptCall, application, budget, gameplay, heap,
    host_value, packages, print_json, query, roundtrip,
    scenarios::{self, Case},
    soak, suspend,
};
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
    TransferLedger,
    GameplayTick,
    TelemetryTransform,
    BuildRules,
    Steering,
    StructuredRoundTrip,
    VmSoak,
    HotReload,
    ExecutionBudget,
    HeapLifetime,
    ModulePackage,
    EntityQuery,
    SuspendResume,
    ModDispatch,
    StreamAlerts,
    PackedChunk,
    WorkerPool,
    HandleLifetime,
    TenantCache,
    PolicyEval,
    NestedCallbacks,
    TextDiagnostics,
    JobSelection,
}

impl Workload {
    fn name(self) -> &'static str {
        match self {
            Self::Dispatch => "dispatch",
            Self::Arithmetic => "arithmetic",
            Self::Histogram => "histogram",
            Self::HostCalls => "host-calls",
            Self::TransferLedger => "transfer-ledger",
            Self::GameplayTick => "gameplay-tick",
            Self::TelemetryTransform => "telemetry-transform",
            Self::BuildRules => "build-rules",
            Self::Steering => "steering",
            Self::StructuredRoundTrip => "structured-round-trip",
            Self::VmSoak => "vm-soak",
            Self::HotReload => "hot-reload",
            Self::ExecutionBudget => "execution-budget",
            Self::HeapLifetime => "heap-lifetime",
            Self::ModulePackage => "module-package",
            Self::EntityQuery => "entity-query",
            Self::SuspendResume => "suspend-resume",
            Self::ModDispatch => "mod-dispatch",
            Self::StreamAlerts => "stream-alerts",
            Self::PackedChunk => "packed-chunk",
            Self::WorkerPool => "worker-pool",
            Self::HandleLifetime => "handle-lifetime",
            Self::TenantCache => "tenant-cache",
            Self::PolicyEval => "policy-eval",
            Self::NestedCallbacks => "nested-callbacks",
            Self::TextDiagnostics => "text-diagnostics",
            Self::JobSelection => "job-selection",
        }
    }

    fn cases(self) -> Vec<Case> {
        let (n, items, expected, batch, steps) = match self {
            Self::TransferLedger => return scenarios::ledger(),
            Self::TelemetryTransform => return vec![scenarios::telemetry()],
            Self::BuildRules => return scenarios::build_rules(),
            Self::Steering => return vec![scenarios::steering()],
            Self::GameplayTick
            | Self::StructuredRoundTrip
            | Self::VmSoak
            | Self::HotReload
            | Self::ExecutionBudget
            | Self::HeapLifetime
            | Self::ModulePackage
            | Self::EntityQuery
            | Self::SuspendResume
            | Self::ModDispatch
            | Self::StreamAlerts
            | Self::PackedChunk
            | Self::WorkerPool
            | Self::HandleLifetime
            | Self::TenantCache
            | Self::PolicyEval
            | Self::NestedCallbacks
            | Self::TextDiagnostics
            | Self::JobSelection => unreachable!("workload has its own driver"),
            Self::Dispatch => (37, vec![], 38, 2000, 1),
            Self::Arithmetic => {
                let n = 20_000;
                let sum = (0..n).fold(0, |acc, i| (acc * 31 + i) % 65_521);
                (n, vec![], sum, 8, n as u32)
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
                (n, items, sum, 8, steps)
            }
            Self::HostCalls => {
                let n = 4096;
                let sum = (0..n).map(|i| host_value(i, i)).sum();
                (n, vec![], sum, 8, n as u32)
            }
        };
        let input = Input {
            n,
            items: Items::Integers(items),
        };
        vec![Case {
            profile: None,
            input,
            expected: Output::Integer(expected),
            host: HostApi::Basic,
            batch,
            steps,
            expected_calls: None,
        }]
    }

    fn explicit_only(self) -> bool {
        self.application()
            || self == Self::WorkerPool
            || matches!(
                self,
                Self::StructuredRoundTrip
                    | Self::VmSoak
                    | Self::HotReload
                    | Self::ExecutionBudget
                    | Self::HeapLifetime
                    | Self::ModulePackage
                    | Self::EntityQuery
                    | Self::SuspendResume
            )
    }

    fn application(self) -> bool {
        matches!(
            self,
            Self::ModDispatch
                | Self::StreamAlerts
                | Self::PackedChunk
                | Self::HandleLifetime
                | Self::TenantCache
                | Self::PolicyEval
                | Self::NestedCallbacks
                | Self::TextDiagnostics
                | Self::JobSelection
        )
    }
}

#[derive(Serialize)]
struct Benchmark {
    workload: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    profile: Option<&'static str>,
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

#[derive(Debug, Serialize, serde::Deserialize)]
pub(crate) struct Distribution {
    pub p50: f64,
    pub p99: f64,
    pub max: f64,
    pub samples: usize,
}

impl Distribution {
    pub(crate) fn new(mut values: Vec<f64>) -> Self {
        values.sort_unstable_by(f64::total_cmp);
        let n = values.len();
        Self {
            p50: (values[(n - 1) / 2] + values[n / 2]) / 2.0,
            p99: values[(99 * n).div_ceil(100) - 1],
            max: values[n - 1],
            samples: n,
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
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tick_replay: Vec<gameplay::TickTiming>,
    #[serde(skip_serializing_if = "Option::is_none")]
    structured_round_trip: Option<Vec<roundtrip::Profile>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    vm_soak: Option<Vec<soak::ResultRow>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hot_reload: Option<gameplay::ReloadTiming>,
    #[serde(skip_serializing_if = "Option::is_none")]
    execution_budget: Option<budget::Report>,
    #[serde(skip_serializing_if = "Option::is_none")]
    heap_lifetime: Option<Vec<heap::Profile>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    module_package: Option<packages::Report>,
    #[serde(skip_serializing_if = "Option::is_none")]
    entity_query: Option<Vec<query::Profile>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    suspend_resume: Option<Vec<suspend::Profile>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    application: Option<application::Report>,
    #[serde(skip_serializing_if = "Option::is_none")]
    worker_pool: Option<soak::PoolReport>,
}

pub(crate) fn bench<E: Engine>(
    samples: u32,
    warmup_batches: u32,
    only: Option<Workload>,
    options: soak::Options,
    json: bool,
) -> Result<()> {
    let mut benchmarks = Vec::new();
    let mut tick_replay = Vec::new();
    for workload in Workload::value_variants()
        .iter()
        .copied()
        .filter(|workload| only.map_or_else(|| !workload.explicit_only(), |only| *workload == only))
        .filter(|workload| !workload.explicit_only())
    {
        if workload == Workload::GameplayTick {
            tick_replay =
                gameplay::measure::<E>(samples, warmup_batches).context("gameplay-tick")?;
        } else {
            for (index, case) in workload.cases().iter().enumerate() {
                benchmarks.push(
                    measure::<E>(workload, index, case, samples, warmup_batches).with_context(
                        || format!("{} {}", workload.name(), case.profile.unwrap_or_default()),
                    )?,
                );
            }
        }
    }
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
        tick_replay,
        structured_round_trip: (only == Some(Workload::StructuredRoundTrip))
            .then(|| roundtrip::measure::<E>(samples, warmup_batches))
            .transpose()?,
        vm_soak: (only == Some(Workload::VmSoak))
            .then(|| soak::measure::<E>(&options))
            .transpose()?,
        hot_reload: (only == Some(Workload::HotReload))
            .then(|| gameplay::hot_reload::<E>(samples))
            .transpose()?,
        execution_budget: (only == Some(Workload::ExecutionBudget))
            .then(|| budget::measure::<E>(samples, warmup_batches))
            .transpose()?,
        heap_lifetime: (only == Some(Workload::HeapLifetime))
            .then(|| heap::measure::<E>(samples, warmup_batches))
            .transpose()?,
        module_package: (only == Some(Workload::ModulePackage))
            .then(|| packages::measure::<E>(samples, warmup_batches))
            .transpose()?,
        entity_query: (only == Some(Workload::EntityQuery))
            .then(|| query::measure::<E>(samples, warmup_batches))
            .transpose()?,
        suspend_resume: (only == Some(Workload::SuspendResume))
            .then(|| suspend::measure::<E>(samples))
            .transpose()?,
        application: only
            .filter(|workload| workload.application())
            .map(|workload| application::measure::<E>(workload, samples, warmup_batches))
            .transpose()?,
        worker_pool: (only == Some(Workload::WorkerPool))
            .then(|| soak::compare::<E>(&options))
            .transpose()?,
    };
    if json {
        return print_json(&report);
    }
    println!(
        "{} ({}) · {} samples per mode · cold samples use a fresh {}",
        report.engine, report.runtime, samples, report.cold_isolation
    );
    if !report.benchmarks.is_empty() {
        println!(
            "{:24} {:>15} {:>15} {:>15} {:>15}",
            "workload", "cold median ns", "cold p95 ns", "warm median ns", "warm p95 ns"
        );
        for bench in report.benchmarks {
            let name = match bench.profile {
                Some(profile) => format!("{}/{}", bench.workload, profile),
                None => bench.workload.to_owned(),
            };
            println!(
                "{:24} {:15.0} {:15.0} {:15.0} {:15.0}",
                name,
                bench.cold.median_ns_per_call,
                bench.cold.p95_ns_per_call,
                bench.warm.median_ns_per_call,
                bench.warm.p95_ns_per_call
            );
        }
    }
    for timing in report.tick_replay {
        timing.print();
    }
    if let Some(profiles) = report.structured_round_trip {
        println!(
            "{:22} {:>6} {:>11} {:>11} {:>11} {:>11}",
            "script", "rows", "total ns", "input ns", "script ns", "output ns"
        );
        for p in profiles {
            println!(
                "{:22} {:6} {:11.0} {:11.0} {:11.0} {:11.0}",
                p.script,
                p.rows,
                p.end_to_end_ns.p50,
                p.input_ns.p50,
                p.script_ns.p50,
                p.output_ns.p50
            );
        }
    }
    if let Some(rows) = report.vm_soak {
        for row in rows {
            row.print();
        }
    }
    if let Some(timing) = report.hot_reload {
        println!(
            "hot-reload: {:.0} ns p50 to activate, {:.0} ns longest swap tick, {:.0} ns p50 to reject invalid source",
            timing.activation_ns.p50, timing.swap_tick_ns.max, timing.reject_ns.p50
        );
    }
    if let Some(budget) = report.execution_budget {
        budget.print();
    }
    if let Some(profiles) = report.heap_lifetime {
        for profile in profiles {
            profile.print();
        }
    }
    if let Some(profile) = report.module_package {
        profile.print();
    }
    if let Some(profiles) = report.entity_query {
        for profile in profiles {
            println!(
                "entity-query {:16} {:5} items: {:.0} ns p50, {:.0} ns p99; {} commands",
                profile.mode,
                profile.items_per_call,
                profile.ns.p50,
                profile.ns.p99,
                profile.commands_per_call
            );
        }
    }
    if let Some(profiles) = report.suspend_resume {
        for profile in profiles {
            profile.print();
        }
    }
    if let Some(application) = report.application {
        application.print();
    }
    if let Some(pool) = report.worker_pool {
        pool.print();
    }
    Ok(())
}

pub(crate) fn cold_sample<E: Engine>(workload: Workload, profile: usize) -> Result<f64> {
    ensure!(
        workload != Workload::GameplayTick && !workload.explicit_only(),
        "this workload does not use the cold-sample driver"
    );
    let cases = workload.cases();
    let case = cases.get(profile).context("unknown workload profile")?;
    time_first_call::<E>(E::workload(workload.name()), case)
}

fn time_first_call<E: Engine>(source: &str, case: &Case) -> Result<f64> {
    let start = Instant::now();
    E::with_script(source, case.host, |call| {
        let actual = call(black_box(&case.input))?;
        let elapsed = start.elapsed();
        validate_output(&actual, &case.expected).context("cold call")?;
        Ok(elapsed.as_secs_f64() * 1e9)
    })
}

fn measure<E: Engine>(
    workload: Workload,
    profile: usize,
    case: &Case,
    samples: u32,
    warmup_batches: u32,
) -> Result<Benchmark> {
    let name = workload.name();
    let source = E::workload(name);
    let cold = if E::PROCESS_GLOBAL {
        let executable = env::current_exe()?;
        (0..samples)
            .map(|_| {
                let output = Command::new(&executable)
                    .args(["cold-sample", name, &profile.to_string()])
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
        time_first_call::<E>(source, case)?;
        (0..samples)
            .map(|_| time_first_call::<E>(source, case))
            .collect::<Result<Vec<_>>>()?
    };
    let warm = E::with_script(source, case.host, |call| {
        if let Some(expected) = &case.expected_calls {
            let (result, calls) = crate::trace_calls(expected.len() + 1, || call(&case.input));
            ensure!(
                result? == case.expected && calls == *expected,
                "ledger result or callback trace differs from oracle"
            );
        }
        for _ in 0..warmup_batches {
            measure_batch(call, case)?;
        }
        (0..samples).map(|_| measure_batch(call, case)).collect()
    })?;
    Ok(Benchmark {
        workload: name,
        profile: case.profile,
        steps_per_call: case.steps,
        checksum: checksum(&case.expected),
        cold: Timing::new(cold, 1),
        warm: Timing::new(warm, case.batch),
    })
}

fn checksum(output: &Output) -> i32 {
    match output {
        Output::Integer(value) => *value,
        Output::TextRows(rows) => {
            let mut hash = 2_166_136_261u32;
            let mut feed = |byte| hash = (hash ^ u32::from(byte)).wrapping_mul(16_777_619);
            for row in rows {
                (row.len() as u64)
                    .to_le_bytes()
                    .into_iter()
                    .for_each(&mut feed);
                for value in row {
                    (value.len() as u64)
                        .to_le_bytes()
                        .into_iter()
                        .for_each(&mut feed);
                    value.bytes().for_each(&mut feed);
                }
            }
            hash as i32
        }
        Output::FloatRows(rows) => rows.iter().flatten().fold(0i32, |hash, value| {
            hash.wrapping_mul(31)
                .wrapping_add((value * 1_000_000.0).round() as i32)
        }),
    }
}

fn validate_output(actual: &Output, expected: &Output) -> Result<()> {
    if let (Output::FloatRows(actual), Output::FloatRows(expected)) = (actual, expected) {
        ensure!(
            actual.len() == expected.len(),
            "vector count differs from oracle"
        );
        for (index, (actual, expected)) in actual
            .iter()
            .flatten()
            .zip(expected.iter().flatten())
            .enumerate()
        {
            ensure!(
                actual.is_finite() && (actual - expected).abs() <= 1e-10,
                "steering component {index}: expected {expected}, got {actual}"
            );
        }
    } else {
        ensure!(actual == expected, "result differs from oracle");
    }
    Ok(())
}

fn measure_batch(call: &mut ScriptCall<'_>, case: &Case) -> Result<f64> {
    let mut actuals = Vec::with_capacity(case.batch as usize);
    let start = Instant::now();
    for _ in 0..case.batch {
        actuals.push(black_box(call(black_box(&case.input))?));
    }
    let elapsed = start.elapsed();
    for actual in actuals {
        validate_output(&actual, &case.expected).context("warm call")?;
    }
    Ok(elapsed.as_secs_f64() * 1e9 / f64::from(case.batch))
}
