use crate::{Engine, HostApi, Input, Items, Output, perf::Distribution};
use anyhow::{Context, Result, ensure};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use std::{env, hint::black_box, process::Command, time::Instant};

#[derive(Clone, Copy, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Mode {
    HostState,
    Native,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Self::HostState => "host-state",
            Self::Native => "native",
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Profile {
    pub mode: Mode,
    pub pending: usize,
    pub trials: u32,
    pub completions: usize,
    pub cancellations: usize,
    pub late_events: usize,
    pub resume_ns: Distribution,
    pub resident_before_submit_bytes: u64,
    pub resident_all_pending_bytes: u64,
    pub resident_after_completion_bytes: u64,
    pub resident_delta_per_pending_job: f64,
}

impl Profile {
    pub(crate) fn print(&self) {
        println!(
            "suspend-resume {:10} {:4} pending jobs: {:.0} ns p50, {:.0} ns p99, {:.1} bytes/job RSS growth",
            self.mode.name(),
            self.pending,
            self.resume_ns.p50,
            self.resume_ns.p99,
            self.resident_delta_per_pending_job
        );
    }
}

pub(crate) fn measure<E: Engine>(samples: u32) -> Result<Vec<Profile>> {
    let mut reports = Vec::new();
    let executable = env::current_exe()?;
    for jobs in [1, 256, 4096] {
        for mode in [Mode::HostState, Mode::Native] {
            if matches!(mode, Mode::Native) && E::NATIVE_SUSPEND.is_none() {
                continue;
            }
            let output = Command::new(&executable)
                .args([
                    "suspend-sample",
                    mode.name(),
                    &jobs.to_string(),
                    &samples.to_string(),
                ])
                .output()?;
            ensure!(
                output.status.success(),
                "suspend {} ({jobs} jobs): {}",
                mode.name(),
                String::from_utf8_lossy(&output.stderr).trim()
            );
            reports.push(serde_json::from_slice(&output.stdout)?);
        }
    }
    Ok(reports)
}

pub(crate) fn sample<E: Engine>(mode: Mode, jobs: usize, samples: u32) -> Result<Profile> {
    ensure!(
        [1, 256, 4096].contains(&jobs) && samples > 0,
        "invalid suspend sample size"
    );
    let source = match mode {
        Mode::HostState => E::workload("suspend-host"),
        Mode::Native => E::NATIVE_SUSPEND.context("adapter has no native suspension benchmark")?,
    };
    E::with_script(source, HostApi::Basic, |call| {
        let mut trace = Input {
            n: -1,
            items: Items::Events(vec![[0; 3]]),
        };
        let mut call_event = |kind, id: usize, value, state| -> Result<Output> {
            let Items::Events(row) = &mut trace.items else {
                unreachable!()
            };
            row[0] = [kind, id as i32, value];
            trace.n = if matches!(mode, Mode::HostState) {
                state
            } else {
                0
            };
            call(black_box(&trace))
        };
        let mut times = Vec::new();
        let (mut before, mut pending_rss, mut after) = (0, 0, 0);
        let (mut cancellations, mut late_events) = (0, 0);
        for trial in 0..samples {
            if trial == 0 {
                before = crate::heap::resident_bytes()?;
            }
            let mut pending = vec![None; jobs];
            for (id, slot) in pending.iter_mut().enumerate() {
                let goal = 1 + (id as i32 * 31 + trial as i32) % 123;
                ensure!(
                    call_event(0, id, goal, -1)? == Output::Integer(-(goal + 1)),
                    "wrong path request"
                );
                *slot = Some(goal);
            }
            if trial == 0 {
                pending_rss = crate::heap::resident_bytes()?;
            }
            for turn in 0..jobs {
                let id = (turn * 131 + 17) % jobs;
                let cost = 1 + (id as i32 * 11 + turn as i32) % 61;
                let goal = pending[id]
                    .take()
                    .expect("permutation visits every job once");
                if jobs > 1 && turn % 4 == 0 {
                    ensure!(
                        call_event(2, id, 0, goal)? == Output::Integer(0),
                        "cancel produced a command"
                    );
                    cancellations += 1;
                } else {
                    let start = Instant::now();
                    let actual = call_event(1, id, cost, goal)?;
                    times.push(start.elapsed().as_secs_f64() * 1e9);
                    ensure!(
                        actual == Output::Integer(goal * 17 + cost * 3 + id as i32 + 1),
                        "wrong path completion command"
                    );
                }
                // The same callback may also arrive after cancellation or completion.
                ensure!(
                    call_event(1, id, cost, -1)? == Output::Integer(0),
                    "late event produced a command"
                );
                late_events += 1;
            }
            after = crate::heap::resident_bytes()?;
        }
        Ok(Profile {
            mode,
            pending: jobs,
            trials: samples,
            completions: times.len(),
            cancellations,
            late_events,
            resume_ns: Distribution::new(times),
            resident_before_submit_bytes: before,
            resident_all_pending_bytes: pending_rss,
            resident_after_completion_bytes: after,
            resident_delta_per_pending_job: (pending_rss as f64 - before as f64) / jobs as f64,
        })
    })
}
