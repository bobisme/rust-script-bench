mod agent;
mod application;
mod budget;
mod gameplay;
mod heap;
mod packages;
mod perf;
mod query;
mod roundtrip;
mod scenarios;
mod soak;
mod stream;
mod suspend;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use serde::Serialize;
use std::{cell::RefCell, path::PathBuf, sync::Arc};

#[derive(Clone)]
pub enum Items {
    Integers(Vec<i32>),
    Events(Vec<[i32; 3]>),
    TextRows(Vec<Vec<String>>),
    FloatRows(Vec<[f64; 6]>),
    Bytes { data: Arc<[u8]>, borrowed: bool },
}

pub struct Input {
    pub n: i32,
    pub items: Items,
}

#[derive(Debug, PartialEq)]
pub enum Output {
    Integer(i32),
    TextRows(Vec<Vec<String>>),
    FloatRows(Vec<[f64; 2]>),
}

pub fn vector_output(rows: Vec<Vec<f64>>) -> Result<Output> {
    rows.into_iter()
        .map(|row| {
            row.try_into()
                .map_err(|_| anyhow::anyhow!("expected exactly two vector components"))
        })
        .collect::<Result<_>>()
        .map(Output::FloatRows)
}

pub type ScriptCall<'a> = dyn FnMut(&Input) -> Result<Output> + 'a;

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
#[repr(i32)]
pub enum HostApi {
    Basic = 0,
    Ledger = 1,
    Gameplay = 2,
    MeteredLedger = 3,
    Reentrant = 4,
    NativeHandles = 5,
}

impl HostApi {
    pub fn has_ledger(self) -> bool {
        matches!(self, Self::Ledger | Self::MeteredLedger)
    }

    pub fn has_gameplay(self) -> bool {
        matches!(self, Self::Gameplay | Self::Reentrant | Self::NativeHandles)
    }
}

pub use application::NativeEntityHandle;
pub use gameplay::{host_command, host_lookup};
pub use heap::record_recycle;
pub use packages::{LoadedPackage, PackageFiles};
pub use roundtrip::{input_ready, output_ready};

#[macro_export]
macro_rules! workloads {
    ($language:literal, $extension:literal) => {
        fn workload(name: &str) -> &'static str {
            macro_rules! source {
                ($name:literal) => {
                    include_str!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../workloads/",
                        $language,
                        "/",
                        $name,
                        ".",
                        $extension
                    ))
                };
            }
            match name {
                "dispatch" => source!("dispatch"),
                "arithmetic" => source!("arithmetic"),
                "histogram" => source!("histogram"),
                "host-calls" => source!("host-calls"),
                "transfer-ledger" => source!("transfer-ledger"),
                "gameplay-tick" => source!("gameplay-tick"),
                "telemetry-transform" => source!("telemetry-transform"),
                "build-rules" => source!("build-rules"),
                "text-identity" => source!("text-identity"),
                "snapshot-migration" => source!("snapshot-migration"),
                "steering" => source!("steering"),
                "entity-query" => source!("entity-query"),
                "suspend-host" => source!("suspend-host"),
                "mod-dispatch" => source!("mod-dispatch"),
                "stream-alerts" => source!("stream-alerts"),
                "packed-chunk" => source!("packed-chunk"),
                "handle-lifetime" => source!("handle-lifetime"),
                "tenant-cache" => source!("tenant-cache"),
                "policy-eval" => source!("policy-eval"),
                "nested-callbacks" => source!("nested-callbacks"),
                "text-diagnostics" => source!("text-diagnostics"),
                "job-selection" => source!("job-selection"),
                _ => unreachable!("unknown workload"),
            }
        }
    };
}

pub trait Engine {
    const ID: &'static str;
    const NAME: &'static str;
    const RUNTIME: &'static str;
    const PROCESS_GLOBAL: bool = false;
    const METER: Option<&'static str> = None;
    const SCORE_COMPILE_TIMEOUT_MS: Option<u64> = None;
    const ENTRY: &'static str;
    const CALLBACK: &'static str;
    const FRESH_HEAP: bool = false;
    const HAS_PACKAGES: bool = false;
    const PREPARED_REINITIALIZES: bool = false;
    const NATIVE_SUSPEND: Option<&'static str> = None;
    const NATIVE_PACKED_SOURCE: Option<&'static str> = None;
    const NATIVE_STREAM: Option<&'static str> = None;
    const NATIVE_HANDLES: Option<&'static str> = None;
    const NATIVE_NESTED: Option<&'static str> = None;
    const PREPARED_TENANT_SOURCE: Option<&'static str> = None;

    fn workload(name: &str) -> &'static str;

    // Starlark's values borrow its module heap. Keep the VM and its entry point
    // alive inside this scope so each adapter can use the same warm-call loop.
    fn with_script<T>(
        source: &str,
        host: HostApi,
        run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T>;

    fn compile_script(_source: &str, _host: HostApi) -> Result<Vec<u8>> {
        bail!("this adapter does not support preparing bytecode")
    }

    fn with_bytecode<T>(
        _bytecode: &[u8],
        _run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T> {
        bail!("this adapter does not support prepared bytecode")
    }

    fn with_fresh_script<T>(
        _source: &str,
        _host: HostApi,
        _run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T> {
        bail!("this adapter does not support fresh evaluation heaps")
    }

    fn load_package(_files: &PackageFiles) -> Result<Box<dyn LoadedPackage>> {
        bail!("this adapter has no in-memory package loader")
    }
}

struct CallbackTrace {
    limit: usize,
    calls: Vec<(HostAction, i32, i32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostAction {
    Step,
    Authorize,
    Audit,
}

thread_local! {
    static TRACE: RefCell<Option<CallbackTrace>> = const { RefCell::new(None) };
}

fn record_callback(action: HostAction, left: i32, right: i32) {
    TRACE.with_borrow_mut(|trace| {
        if let Some(trace) = trace
            && trace.calls.len() < trace.limit
        {
            trace.calls.push((action, left, right));
        }
    });
}

fn trace_calls<T>(limit: usize, run: impl FnOnce() -> T) -> (T, Vec<(HostAction, i32, i32)>) {
    TRACE.with_borrow_mut(|trace| {
        *trace = Some(CallbackTrace {
            limit,
            calls: Vec::new(),
        });
    });
    let result = run();
    let calls = TRACE
        .with_borrow_mut(Option::take)
        .expect("active trace")
        .calls;
    (result, calls)
}

pub fn host_step(value: i32, index: i32) -> i32 {
    record_callback(HostAction::Step, value, index);
    host_value(value, index)
}

pub fn host_authorize(account: i32, proposed: i32) -> i32 {
    record_callback(HostAction::Authorize, account, proposed);
    authorize_value(account, proposed)
}

pub fn host_audit(index: i32, balance: i32) -> i32 {
    record_callback(HostAction::Audit, index, balance);
    host_value(index, balance)
}

fn authorize_value(account: i32, proposed: i32) -> i32 {
    i32::from(host_value(account, proposed) >= 35)
}

fn host_value(value: i32, index: i32) -> i32 {
    ((i64::from(value) * 37 + i64::from(index) * 17 + 11).rem_euclid(101)) as i32
}

pub fn integer_result(value: f64) -> Result<i32> {
    if value.fract() == 0.0 && value >= i32::MIN as f64 && value <= i32::MAX as f64 {
        Ok(value as i32)
    } else {
        bail!("expected a 32-bit integer, got {value}")
    }
}

#[derive(Parser)]
#[command(about = "Benchmark an embedded scripting engine")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Measure checked workloads
    Bench {
        /// Number of timed samples per workload and mode
        #[arg(long, default_value_t = 25, value_parser = clap::value_parser!(u32).range(1..=10000))]
        samples: u32,
        /// Untimed batches before collecting warm samples
        #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u32).range(0..=10000))]
        warmup_batches: u32,
        /// Run just this workload
        #[arg(long, value_enum)]
        workload: Option<perf::Workload>,
        #[command(flatten)]
        soak: soak::Options,
        /// Emit the report as one JSON object
        #[arg(long)]
        json: bool,
    },
    #[command(hide = true)]
    ColdSample {
        #[arg(value_enum)]
        workload: perf::Workload,
        #[arg(default_value_t = 0)]
        profile: usize,
    },
    #[command(hide = true)]
    SoakWorker {
        #[arg(value_enum)]
        scenario: soak::Scenario,
    },
    #[command(hide = true)]
    ThreadPoolSample {
        #[arg(value_enum)]
        scenario: soak::Scenario,
        count: usize,
        seconds: u64,
        rate: usize,
    },
    #[command(hide = true)]
    TenantSlot {
        #[arg(long)]
        bytecode: Option<PathBuf>,
    },
    #[command(hide = true)]
    BudgetSample { samples: u32, warmup_batches: u32 },
    #[command(hide = true)]
    HeapSample {
        #[arg(value_enum)]
        scenario: heap::Scenario,
        #[arg(value_enum)]
        mode: heap::Mode,
        samples: u32,
        warmup_batches: u32,
    },
    #[command(hide = true)]
    SuspendSample {
        #[arg(value_enum)]
        mode: suspend::Mode,
        jobs: usize,
        samples: u32,
    },
    /// Print the agent-facing task, ABI, and public examples
    Prompt {
        #[arg(value_enum)]
        task: agent::Task,
        /// Use the shared language subset for Scheme or Lua
        #[arg(long)]
        portable: bool,
    },
    /// Grade one submission against public or held-back cases
    Score {
        #[arg(value_enum)]
        task: agent::Task,
        script: PathBuf,
        /// Only run the examples from the prompt
        #[arg(long)]
        public: bool,
        /// Wall-clock deadline per case, including subprocess startup
        #[arg(long, default_value_t = 3_000, value_parser = clap::value_parser!(u64).range(1..=600_000))]
        timeout_ms: u64,
        /// Emit the report as one JSON object
        #[arg(long)]
        json: bool,
    },
    #[command(hide = true)]
    ScoreCompile {
        script: PathBuf,
        bytecode: PathBuf,
        output: PathBuf,
        #[arg(long, value_enum)]
        host: HostApi,
    },
    #[command(hide = true)]
    ScoreCase {
        #[arg(value_enum)]
        task: agent::Task,
        script: PathBuf,
        output: PathBuf,
        case: usize,
        #[arg(long)]
        public: bool,
    },
}

pub fn run<E: Engine>() -> Result<()> {
    match Cli::parse().command {
        Command::Bench {
            samples,
            warmup_batches,
            workload,
            soak,
            json,
        } => perf::bench::<E>(samples, warmup_batches, workload, soak, json),
        Command::ColdSample { workload, profile } => {
            print_json(&perf::cold_sample::<E>(workload, profile)?)
        }
        Command::SoakWorker { scenario } => soak::worker::<E>(scenario),
        Command::ThreadPoolSample {
            scenario,
            count,
            seconds,
            rate,
        } => print_json(&soak::thread_sample::<E>(scenario, count, seconds, rate)?),
        Command::TenantSlot { bytecode } => application::tenant_worker::<E>(bytecode.as_deref()),
        Command::BudgetSample {
            samples,
            warmup_batches,
        } => print_json(&budget::sample::<E>(samples, warmup_batches)?),
        Command::HeapSample {
            scenario,
            mode,
            samples,
            warmup_batches,
        } => print_json(&heap::sample::<E>(scenario, mode, samples, warmup_batches)?),
        Command::SuspendSample {
            mode,
            jobs,
            samples,
        } => print_json(&suspend::sample::<E>(mode, jobs, samples)?),
        Command::Prompt { task, portable } => agent::prompt::<E>(task, portable),
        Command::Score {
            task,
            script,
            public,
            timeout_ms,
            json,
        } => agent::score::<E>(task, &script, public, timeout_ms, json),
        Command::ScoreCompile {
            script,
            bytecode,
            output,
            host,
        } => agent::score_compile::<E>(&script, &bytecode, &output, host),
        Command::ScoreCase {
            task,
            script,
            output,
            case,
            public,
        } => agent::score_case::<E>(task, &script, &output, case, public),
    }
}

fn print_json(report: &impl Serialize) -> Result<()> {
    println!("{}", serde_json::to_string(report)?);
    Ok(())
}
