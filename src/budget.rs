use crate::{
    Engine, HostAction, HostApi, Input, Items, ScriptCall, perf::Distribution, scenarios,
    trace_calls,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    env,
    fs::File,
    process::Command,
    thread,
    time::{Duration, Instant},
};

#[derive(Serialize)]
#[serde(rename_all = "snake_case", tag = "status")]
pub(crate) enum Report {
    Unsupported { reason: String },
    Measured(Measurements),
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Measurements {
    mechanism: String,
    unlimited_ns: Distribution,
    limited_ns: Distribution,
    rejected_ns: Distribution,
    recovery_ns: Distribution,
    staged_audits_before_rejection: usize,
}

#[derive(Default)]
struct Publication {
    balances: Vec<i32>,
    journal: Vec<(i32, i32)>,
}

fn stage_balances(
    accounts: usize,
    events: &[[i32; 3]],
    receipts: &[(i32, i32)],
) -> Result<Vec<i32>> {
    let mut balances = vec![10; accounts];
    for &(index, new_recipient_balance) in receipts {
        let &[sender, recipient, amount] =
            events.get(index as usize).context("invalid audit index")?;
        balances[(sender - 1) as usize] -= amount;
        balances[(recipient - 1) as usize] += amount;
        ensure!(
            balances[(recipient - 1) as usize] == new_recipient_balance,
            "audit result differs from staged balance"
        );
    }
    Ok(balances)
}

fn audit_receipts(calls: &[(HostAction, i32, i32)]) -> impl Iterator<Item = (i32, i32)> + '_ {
    calls.iter().filter_map(|&(action, index, balance)| {
        (action == HostAction::Audit).then_some((index, balance))
    })
}

impl Report {
    pub(crate) fn print(&self) {
        match self {
            Self::Unsupported { reason } => println!("execution-budget: {reason}"),
            Self::Measured(Measurements {
                mechanism,
                unlimited_ns,
                limited_ns,
                rejected_ns,
                recovery_ns,
                ..
            }) => {
                println!(
                    "execution-budget ({mechanism}): {:.0} ns p50 unlimited, {:.0} ns limited, {:.0} ns rejection, {:.0} ns recovery",
                    unlimited_ns.p50, limited_ns.p50, rejected_ns.p50, recovery_ns.p50
                );
            }
        }
    }
}

pub(crate) fn measure<E: Engine>(samples: u32, warmups: u32) -> Result<Report> {
    if E::METER.is_none() {
        return Ok(Report::Unsupported {
            reason: "per-call execution limit unavailable in this adapter".into(),
        });
    }
    // Keep the timeout watchdog outside the runtime under measurement.
    let directory = tempfile::tempdir()?;
    let stdout = directory.path().join("report");
    let stderr = directory.path().join("errors");
    let mut child = Command::new(env::current_exe()?)
        .args(["budget-sample", &samples.to_string(), &warmups.to_string()])
        .stdout(File::create(&stdout)?)
        .stderr(File::create(&stderr)?)
        .spawn()?;
    let start = Instant::now();
    let deadline = Duration::from_secs(30 + u64::from(samples + warmups) / 10);
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(
                status.success(),
                "budget worker failed: {}",
                std::fs::read_to_string(stderr)?.trim()
            );
            let report = std::fs::read(stdout)?;
            return Ok(Report::Measured(serde_json::from_slice(&report)?));
        }
        if start.elapsed() >= deadline {
            let _ = child.kill();
            child.wait()?;
            anyhow::bail!("budget worker exceeded its wall-clock deadline");
        }
        thread::sleep(Duration::from_millis(5));
    }
}

pub(crate) fn sample<E: Engine>(samples: u32, warmups: u32) -> Result<Measurements> {
    ensure!(samples > 0, "at least one budget sample is required");
    let mechanism = E::METER.context("execution limiter unavailable")?;
    let source = stress_source::<E>()?;
    let case = scenarios::ledger().remove(0);
    let Items::Events(events) = &case.input.items else {
        unreachable!()
    };
    let accounts = case.input.n as usize;
    let expected_calls = case.expected_calls.as_ref().expect("ledger calls");
    let long = Input {
        n: -case.input.n,
        items: case.input.items.clone(),
    };
    let crate::Output::Integer(expected) = case.expected else {
        unreachable!()
    };
    let expected_long = expected * REPETITIONS;
    let normal = |call: &mut ScriptCall<'_>, publication: &mut Publication| -> Result<f64> {
        let start = Instant::now();
        let (result, staged) = trace_calls(expected_calls.len() + 1, || call(&case.input));
        let result = result?;
        let elapsed = start.elapsed().as_secs_f64() * 1e9;
        ensure!(
            result == case.expected && staged == *expected_calls,
            "normal ledger call differs from oracle"
        );
        let receipts: Vec<_> = audit_receipts(&staged).collect();
        publication.balances = stage_balances(accounts, events, &receipts)?;
        publication.journal.extend(receipts);
        Ok(elapsed)
    };
    let unlimited = E::with_script(&source, HostApi::Ledger, |call| {
        ensure!(
            call(&long)? == crate::Output::Integer(expected_long),
            "unlimited stress input differs from oracle"
        );
        normal_calls(call, samples, warmups, &normal)
    })?;
    let (limited, rejected, recovery, staged_audits_before_rejection) =
        E::with_script(&source, HostApi::MeteredLedger, |call| {
            let limited = normal_calls(call, samples, warmups, &normal)?;
            let mut rejected = Vec::new();
            let mut recovery = Vec::new();
            let mut staged_audits = usize::MAX;
            let mut publication = Publication::default();
            normal(call, &mut publication)?;
            let balances = publication.balances.clone();
            let audits_per_call = publication.journal.len();
            ensure!(audits_per_call > 0, "control call must publish an audit");
            for _ in 0..samples {
                let checkpoint = publication.journal.len();
                let start = Instant::now();
                let (result, staged) =
                    trace_calls(expected_calls.len() * REPETITIONS as usize + 1, || {
                        call(&long)
                    });
                rejected.push(start.elapsed().as_secs_f64() * 1e9);
                let Err(error) = result else {
                    anyhow::bail!("over-budget ledger call completed");
                };
                ensure!(
                    is_limit_error(&error),
                    "expected the runtime's limit error, got {error:#}"
                );
                let audits = audit_receipts(&staged).count();
                let partial: Vec<_> =
                    audit_receipts(&staged[..staged.len().min(expected_calls.len())]).collect();
                let discarded = stage_balances(accounts, events, &partial)?;
                ensure!(
                    audits > 0
                        && discarded.iter().any(|balance| *balance != 10)
                        && publication.journal.len() == checkpoint
                        && publication.balances == balances,
                    "rejected call must leave published audits and balances intact"
                );
                staged_audits = staged_audits.min(audits);
                recovery.push(normal(call, &mut publication).context("reuse runtime after limit")?);
                ensure!(
                    publication.journal.len() == checkpoint + audits_per_call
                        && publication.balances == balances,
                    "recovery did not publish its own audits and balances"
                );
            }
            Ok((limited, rejected, recovery, staged_audits))
        })?;
    Ok(Measurements {
        mechanism: mechanism.into(),
        unlimited_ns: Distribution::new(unlimited),
        limited_ns: Distribution::new(limited),
        rejected_ns: Distribution::new(rejected),
        recovery_ns: Distribution::new(recovery),
        staged_audits_before_rejection,
    })
}

fn normal_calls(
    call: &mut ScriptCall<'_>,
    samples: u32,
    warmups: u32,
    normal: &impl Fn(&mut ScriptCall<'_>, &mut Publication) -> Result<f64>,
) -> Result<Vec<f64>> {
    let mut publication = Publication::default();
    for _ in 0..warmups {
        normal(call, &mut publication)?;
        publication.journal.clear();
    }
    (0..samples)
        .map(|_| {
            let time = normal(call, &mut publication);
            publication.journal.clear();
            time
        })
        .collect()
}

fn is_limit_error(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}").to_lowercase();
    [
        "budget",
        "limit",
        "interrupted",
        "too many operations",
        "terminated",
    ]
    .iter()
    .any(|reason| text.contains(reason))
}

const REPETITIONS: i32 = 16_384;

fn stress_source<E: Engine>() -> Result<String> {
    // Keep the same twelve-row ABI for the control and over-budget calls.
    // A negative account count only reaches the benchmark wrapper.
    let (declaration, renamed, wrapper) = match E::NAME {
        "Lua" => (
            "function run(",
            "function ledger_run(",
            r#"
function run(n, items)
    if n >= 0 then return ledger_run(n, items) end
    local sum = 0
    for i = 1, REPETITIONS do sum = sum + ledger_run(-n, items) end
    return sum
end"#,
        ),
        "Scheme" => (
            "(define (run ",
            "(define (ledger-run ",
            r#"
(define (run n items)
  (if (>= n 0)
      (ledger-run n items)
      (let loop ((remaining REPETITIONS) (sum 0))
        (if (= remaining 0)
            sum
            (loop (- remaining 1) (+ sum (ledger-run (- n) items)))))))"#,
        ),
        "Starlark" => (
            "def run(",
            "def ledger_run(",
            r#"
def run(n, items):
    if n >= 0:
        return ledger_run(n, items)
    result = 0
    for turn in range(REPETITIONS):
        result += ledger_run(-n, items)
    return result"#,
        ),
        "JavaScript" => (
            "function run(",
            "function ledger_run(",
            r#"
function run(n, items) {
    if (n >= 0) return ledger_run(n, items);
    let result = 0;
    for (let turn = 0; turn < REPETITIONS; turn++) result += ledger_run(-n, items);
    return result;
}"#,
        ),
        "Rhai" | "Rune" => (
            "fn run(",
            "fn ledger_run(",
            r#"
fn run(n, items) {
    if n >= 0 { return ledger_run(n, items); }
    let result = 0;
    for turn in 0..REPETITIONS {
        result += ledger_run(-n, items);
    }
    result
}"#,
        ),
        _ => anyhow::bail!("missing ledger wrapper for {}", E::NAME),
    };
    let original = E::workload("transfer-ledger");
    ensure!(
        original.matches(declaration).count() == 1,
        "ambiguous reference ledger entry"
    );
    let wrapper = wrapper.replace("REPETITIONS", &REPETITIONS.to_string());
    let wrapper = if E::NAME == "Rune" {
        wrapper.replacen("fn run(", "pub fn run(", 1)
    } else {
        wrapper
    };
    Ok(format!(
        "{}\n{wrapper}\n",
        original.replacen(declaration, renamed, 1)
    ))
}
