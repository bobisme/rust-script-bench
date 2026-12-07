use crate::{
    Engine, HostApi, Input, Items, Output, ScriptCall, gameplay, perf::Distribution, scenarios,
};
use anyhow::{Context, Result, ensure};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    env, fs,
    hint::black_box,
    process::Command,
    time::{Duration, Instant},
};

thread_local! {
    static RETIREMENTS: RefCell<Vec<f64>> = const { RefCell::new(Vec::new()) };
}

pub fn record_recycle(duration: Duration) {
    RETIREMENTS.with_borrow_mut(|samples| samples.push(duration.as_secs_f64() * 1e9));
}

pub(crate) fn resident_bytes() -> Result<u64> {
    let status = fs::read_to_string("/proc/self/status").context("read Linux process RSS")?;
    let kib: u64 = status
        .lines()
        .find(|line| line.starts_with("VmRSS:"))
        .and_then(|line| line.split_whitespace().nth(1))
        .context("missing VmRSS")?
        .parse()?;
    Ok(kib * 1024)
}

#[derive(Clone, Copy, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Scenario {
    Telemetry,
    Gameplay,
}

impl Scenario {
    fn name(self) -> &'static str {
        match self {
            Self::Telemetry => "telemetry",
            Self::Gameplay => "gameplay",
        }
    }
}

#[derive(Clone, Copy, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Mode {
    Resident,
    FreshEvaluation,
    GuestCache,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Self::Resident => "resident",
            Self::FreshEvaluation => "fresh-evaluation",
            Self::GuestCache => "guest-cache",
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Sample {
    requests: u32,
    resident_bytes: u64,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Profile {
    pub scenario: Scenario,
    pub mode: Mode,
    pub latency_ns: Distribution,
    pub final_quarter_ns: Distribution,
    pub recycle_ns: Option<Distribution>,
    pub baseline_resident_bytes: u64,
    resident_samples: Vec<Sample>,
    pub resident_after_unload_bytes: u64,
    pub resident_growth_bytes_per_request: f64,
}

impl Profile {
    pub(crate) fn print(&self) {
        println!(
            "heap-lifetime {} / {}: {:.0} ns p99 in final quarter, {:.1} bytes/request RSS slope",
            self.scenario.name(),
            self.mode.name(),
            self.final_quarter_ns.p99,
            self.resident_growth_bytes_per_request
        );
    }
}

pub(crate) fn measure<E: Engine>(samples: u32, warmups: u32) -> Result<Vec<Profile>> {
    let binary = env::current_exe()?;
    let mut reports = Vec::new();
    for scenario in [Scenario::Telemetry, Scenario::Gameplay] {
        for mode in [Mode::Resident, Mode::FreshEvaluation, Mode::GuestCache] {
            if matches!(mode, Mode::FreshEvaluation) && !E::FRESH_HEAP {
                continue;
            }
            if matches!(mode, Mode::GuestCache)
                && (!matches!(scenario, Scenario::Telemetry) || guest_cache_source::<E>().is_none())
            {
                continue;
            }
            let output = Command::new(&binary)
                .args([
                    "heap-sample",
                    scenario.name(),
                    mode.name(),
                    &samples.to_string(),
                    &warmups.to_string(),
                ])
                .output()?;
            ensure!(
                output.status.success(),
                "heap {} / {}: {}",
                scenario.name(),
                mode.name(),
                String::from_utf8_lossy(&output.stderr).trim()
            );
            reports.push(serde_json::from_slice(&output.stdout)?);
        }
    }
    Ok(reports)
}

fn telemetry_trace() -> Vec<scenarios::Case> {
    let Items::TextRows(rows) = scenarios::telemetry().input.items else {
        unreachable!()
    };
    (0..16)
        .map(|epoch| {
            let mut next = rows.clone();
            // Retain the same one-quarter of the decoded records in Rust. Rotate
            // message contents in the rest, with the same trace for each heap mode.
            for (i, row) in next.iter_mut().enumerate().skip(32) {
                row[2] = rows[32 + (i - 32 + epoch * 7) % 96][2].clone();
            }
            let mut case = scenarios::telemetry_case(next);
            case.input.n = epoch as i32;
            case
        })
        .collect()
}

fn guest_cache_source<E: Engine>() -> Option<String> {
    let (declaration, renamed, suffix) = match E::NAME {
        "Lua" => (
            "function run(",
            "local function transform(",
            r#"
local cache = {}
function run(n, items)
    if n < 0 then return cache[-n - 1] end
    local out = transform(n, items)
    local kept = {}
    for i = 1, 32 do kept[i] = out[i] end
    cache[n] = kept
    return out
end"#,
        ),
        "JavaScript" => (
            "function run(",
            "function transform(",
            r#"
const cache = Array(16);
function run(n, items) {
    if (n < 0) return cache[-n - 1];
    const out = transform(n, items);
    cache[n] = out.slice(0, 32);
    return out;
}"#,
        ),
        "Starlark" => (
            "def run(",
            "def transform(",
            r#"
cache = [None] * 16
def run(n, items):
    if n < 0:
        return cache[-n - 1]
    out = transform(n, items)
    cache[n] = out[:32]
    return out"#,
        ),
        _ => return None,
    };
    let original = E::workload("telemetry-transform");
    Some(format!(
        "{}\n{suffix}\n",
        original.replacen(declaration, renamed, 1)
    ))
}

pub(crate) fn sample<E: Engine>(
    scenario: Scenario,
    mode: Mode,
    samples: u32,
    warmups: u32,
) -> Result<Profile> {
    ensure!(samples > 0, "at least one heap sample is required");
    let telemetry = telemetry_trace();
    let replay = gameplay::soak_replay();
    let (script, host) = match scenario {
        Scenario::Telemetry => ("telemetry-transform", HostApi::Basic),
        Scenario::Gameplay => ("gameplay-tick", HostApi::Gameplay),
    };
    let baseline_resident_bytes = resident_bytes()?;
    let invoke = |call: &mut ScriptCall<'_>| -> Result<_> {
        let mut request = |index: u32| -> Result<f64> {
            match scenario {
                Scenario::Telemetry => {
                    let case = &telemetry[index as usize % telemetry.len()];
                    let start = Instant::now();
                    let output = call(black_box(&case.input))?;
                    let ns = start.elapsed().as_secs_f64() * 1e9;
                    ensure!(output == case.expected, "telemetry differs from oracle");
                    Ok(ns)
                }
                Scenario::Gameplay => {
                    replay.reset();
                    let start = Instant::now();
                    replay.grade(call)?;
                    Ok(start.elapsed().as_secs_f64() * 1e9)
                }
            }
        };
        for i in 0..warmups {
            request(i)?;
        }
        RETIREMENTS.with_borrow_mut(Vec::clear);
        let mut rss = vec![Sample {
            requests: 0,
            resident_bytes: resident_bytes()?,
        }];
        let mut times = Vec::with_capacity(samples as usize);
        for i in 0..samples {
            times.push(request(warmups + i)?);
            if (i + 1) % 64 == 0 || i + 1 == samples {
                rss.push(Sample {
                    requests: i + 1,
                    resident_bytes: resident_bytes()?,
                });
            }
        }
        if matches!(mode, Mode::GuestCache) {
            for index in (warmups + samples).saturating_sub(16)..warmups + samples {
                let slot = index as usize % telemetry.len();
                let probe = Input {
                    n: -(slot as i32 + 1),
                    items: Items::TextRows(Vec::new()),
                };
                let Output::TextRows(expected) = &telemetry[slot].expected else {
                    unreachable!()
                };
                ensure!(
                    call(&probe)? == Output::TextRows(expected[..32].to_vec()),
                    "guest cache did not retain the checked records in slot {slot}"
                );
            }
        }
        Ok((times, rss))
    };
    let source = E::workload(script);
    let (times, resident_samples) = match mode {
        Mode::Resident => E::with_script(source, host, invoke),
        Mode::FreshEvaluation => E::with_fresh_script(source, host, invoke),
        Mode::GuestCache => {
            ensure!(
                matches!(scenario, Scenario::Telemetry),
                "guest cache runs telemetry"
            );
            let source =
                guest_cache_source::<E>().context("adapter has no guest cache workload")?;
            E::with_script(&source, host, invoke)
        }
    }?;
    let final_quarter_ns = Distribution::new(times[(samples as usize * 3) / 4..].to_vec());
    let resize = RETIREMENTS.take();
    let recycle_ns = (!resize.is_empty()).then(|| Distribution::new(resize));
    let first = &resident_samples[0];
    let last = resident_samples
        .last()
        .expect("at least one request was sampled");
    let resident_growth_bytes_per_request =
        (last.resident_bytes as f64 - first.resident_bytes as f64) / f64::from(samples);
    Ok(Profile {
        scenario,
        mode,
        latency_ns: Distribution::new(times),
        final_quarter_ns,
        recycle_ns,
        baseline_resident_bytes,
        resident_samples,
        resident_after_unload_bytes: resident_bytes()?,
        resident_growth_bytes_per_request,
    })
}
