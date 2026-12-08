mod data;
mod handles;
mod mods;
mod nested;
mod tenants;

use crate::{
    Engine, Input, Items, Output,
    perf::{Distribution, Workload},
    stream,
};
use anyhow::{Context, Result};
use serde::Serialize;
use std::{collections::BTreeMap, fs, time::Instant};

pub use handles::NativeEntityHandle;

pub(crate) use tenants::worker as tenant_worker;

#[derive(Serialize)]
pub(crate) struct Report {
    workload: Workload,
    profiles: Vec<Profile>,
}

#[derive(Serialize)]
pub(crate) struct Profile {
    mode: &'static str,
    size: usize,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub latency_ns: BTreeMap<&'static str, Distribution>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub counts: BTreeMap<&'static str, u64>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub rates: BTreeMap<&'static str, f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unsupported: Option<&'static str>,
}

impl Profile {
    pub fn new(mode: &'static str, size: usize) -> Self {
        Self {
            mode,
            size,
            latency_ns: BTreeMap::new(),
            counts: BTreeMap::new(),
            rates: BTreeMap::new(),
            unsupported: None,
        }
    }

    pub fn unsupported(mode: &'static str, reason: &'static str) -> Self {
        Self {
            unsupported: Some(reason),
            ..Self::new(mode, 0)
        }
    }

    pub fn record(&mut self, phase: &'static str, samples: Vec<f64>) {
        if !samples.is_empty() {
            self.latency_ns.insert(phase, Distribution::new(samples));
        }
    }
}

impl Report {
    pub fn print(&self) {
        for profile in &self.profiles {
            if let Some(reason) = profile.unsupported {
                println!(
                    "{:?} / {}: unsupported ({reason})",
                    self.workload, profile.mode
                );
                continue;
            }
            println!("{:?} / {} / {}", self.workload, profile.mode, profile.size);
            for (phase, ns) in &profile.latency_ns {
                println!(
                    "  {phase}: {:.0} ns p50, {:.0} ns p99 ({} samples)",
                    ns.p50, ns.p99, ns.samples
                );
            }
            for (name, count) in &profile.counts {
                println!("  {name}: {count}");
            }
            for (name, rate) in &profile.rates {
                println!("  {name}: {rate:.2}");
            }
        }
    }
}

pub(crate) fn measure<E: Engine>(workload: Workload, samples: u32, warmups: u32) -> Result<Report> {
    let profiles = match workload {
        Workload::ModDispatch => mods::measure::<E>(samples, warmups),
        Workload::StreamAlerts => stream::measure::<E>(samples, warmups),
        Workload::PackedChunk => data::packed::<E>(samples, warmups),
        Workload::HandleLifetime => handles::measure::<E>(samples, warmups),
        Workload::TenantCache => tenants::measure::<E>(samples, warmups),
        Workload::PolicyEval => data::policy::<E>(samples, warmups),
        Workload::NestedCallbacks => nested::measure::<E>(samples, warmups),
        Workload::TextDiagnostics => data::diagnostics::<E>(samples, warmups),
        Workload::JobSelection => data::jobs::<E>(samples, warmups),
        _ => unreachable!("workload has a different driver"),
    }
    .with_context(|| format!("{workload:?}"))?;
    Ok(Report { workload, profiles })
}

pub(crate) fn event_input(n: i32, rows: Vec<[i32; 3]>) -> Input {
    Input {
        n,
        items: Items::Events(rows),
    }
}

pub(crate) fn text_input(rows: Vec<Vec<String>>) -> Input {
    Input {
        n: 0,
        items: Items::TextRows(rows),
    }
}

pub(crate) fn text_rows(output: Output) -> Result<Vec<Vec<String>>> {
    match output {
        Output::TextRows(rows) => Ok(rows),
        _ => anyhow::bail!("expected text rows"),
    }
}

pub(crate) fn integer(output: Output) -> Result<i32> {
    match output {
        Output::Integer(value) => Ok(value),
        _ => anyhow::bail!("expected an integer"),
    }
}

pub(crate) fn elapsed_ns(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1e9
}

pub(crate) fn rss() -> Result<u64> {
    let status = fs::read_to_string("/proc/self/status")?;
    let kib: u64 = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))
        .and_then(|value| value.split_whitespace().next())
        .context("missing process RSS")?
        .parse()?;
    Ok(kib * 1024)
}

pub(crate) fn lookup(id: i32, field: i32) -> Option<i32> {
    match field {
        -10 => handles::lookup(id),
        _ => stream::lookup(id, field),
    }
}

pub(crate) fn command(id: i32, value: i32) -> bool {
    stream::command(id, value)
}
