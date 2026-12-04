mod agent;
mod perf;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use serde::Serialize;
use std::{cell::RefCell, path::PathBuf};

#[derive(Clone)]
pub enum Items {
    Integers(Vec<i32>),
    Events(Vec<[i32; 3]>),
}

pub struct Input {
    pub n: i32,
    pub items: Items,
}

pub type ScriptCall<'a> = dyn FnMut(&Input) -> Result<i32> + 'a;

pub trait Engine {
    const ID: &'static str;
    const NAME: &'static str;
    const RUNTIME: &'static str;
    const PROCESS_GLOBAL: bool = false;
    const SCORE_COMPILE_TIMEOUT_MS: Option<u64> = None;
    const ENTRY: &'static str;
    const CALLBACK: &'static str;

    fn workload(name: &str) -> &'static str;

    // Starlark's values borrow its module heap. Keep the VM and its entry point
    // alive inside this scope so each adapter can use the same warm-call loop.
    fn with_script<T>(
        source: &str,
        events: bool,
        run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T>;

    fn compile_script(_source: &str, _events: bool) -> Result<Vec<u8>> {
        bail!("this adapter does not support preparing bytecode")
    }

    fn with_bytecode<T>(
        _bytecode: &[u8],
        _run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T> {
        bail!("this adapter does not support prepared bytecode")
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
        /// Emit the report as one JSON object
        #[arg(long)]
        json: bool,
    },
    #[command(hide = true)]
    ColdSample {
        #[arg(value_enum)]
        workload: perf::Workload,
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
        #[arg(long)]
        events: bool,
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
            json,
        } => perf::bench::<E>(samples, warmup_batches, workload, json),
        Command::ColdSample { workload } => print_json(&perf::cold_sample::<E>(workload)?),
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
            events,
        } => agent::score_compile::<E>(&script, &bytecode, &output, events),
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
