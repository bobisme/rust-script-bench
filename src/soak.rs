use crate::{Engine, HostApi, gameplay, perf::Distribution, scenarios};
use anyhow::{Context, Result, ensure};
use clap::{Args, ValueEnum};
use serde::Serialize;
use std::{
    env, fs,
    io::{self, BufRead, BufReader, BufWriter, Write},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Args)]
pub(crate) struct Options {
    /// Seconds per VM count and scenario for vm-soak
    #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u64).range(1..=3600))]
    soak_seconds: u64,
    /// Total offered requests per second for vm-soak
    #[arg(long, default_value_t = 1000, value_parser = clap::value_parser!(u32).range(1..=100_000))]
    soak_rate: u32,
    /// Comma-separated counts for vm-soak
    #[arg(long, default_value = "1,2,4,8", value_delimiter = ',', value_parser = clap::value_parser!(u8).range(1..=32))]
    soak_workers: Vec<u8>,
}

#[derive(Clone, Copy, Serialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Scenario {
    Gameplay,
    Telemetry,
}

impl Scenario {
    fn name(self) -> &'static str {
        match self {
            Self::Gameplay => "gameplay",
            Self::Telemetry => "telemetry",
        }
    }
}

#[derive(Serialize)]
pub(crate) struct ResultRow {
    scenario: Scenario,
    workers: usize,
    seconds: u64,
    offered_requests: usize,
    completed_requests: usize,
    completed_after_window: usize,
    completed_per_second: f64,
    latency_ns: Option<Distribution>,
    queue_delay_ns: Option<Distribution>,
    idle_resident_bytes: u64,
    loaded_resident_bytes: u64,
    peak_sampled_resident_bytes: u64,
    resident_samples: Vec<ResidentSample>,
    resident_bytes_after_retirement: u64,
    resident_bytes_after_restart: u64,
}

#[derive(Serialize)]
struct ResidentSample {
    elapsed_ms: u128,
    resident_bytes: u64,
}

impl ResultRow {
    pub(crate) fn print(&self) {
        let p99 = self
            .latency_ns
            .as_ref()
            .map_or(0.0, |value| value.p99 / 1e6);
        println!(
            "vm-soak {} / {} workers: {}/{} complete, {:.1}/s, {:.3} ms p99, {:.1} MiB sampled peak RSS",
            self.scenario.name(),
            self.workers,
            self.completed_requests,
            self.offered_requests,
            self.completed_per_second,
            p99,
            self.peak_sampled_resident_bytes as f64 / 1_048_576.0
        );
    }
}

struct Worker {
    process: Child,
    input: BufWriter<ChildStdin>,
    output: BufReader<ChildStdout>,
    response: String,
}

impl Worker {
    fn spawn(scenario: Scenario) -> Result<Self> {
        let mut process = Command::new(env::current_exe()?)
            .args(["soak-worker", scenario.name()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let input = BufWriter::new(process.stdin.take().expect("piped stdin"));
        let output = BufReader::new(process.stdout.take().expect("piped stdout"));
        let mut worker = Self {
            process,
            input,
            output,
            response: String::new(),
        };
        worker.expect("idle")?;
        Ok(worker)
    }

    fn send(&mut self, message: &str) -> Result<()> {
        writeln!(self.input, "{message}")?;
        self.input.flush()?;
        Ok(())
    }

    fn stop(&mut self) -> Result<()> {
        self.send("retire")?;
        self.expect("idle")?;
        self.send("quit")?;
        ensure!(self.process.wait()?.success(), "soak worker failed to exit");
        Ok(())
    }

    fn expect(&mut self, answer: &str) -> Result<()> {
        self.response.clear();
        ensure!(
            self.output.read_line(&mut self.response)? != 0,
            "soak worker ended before {answer}"
        );
        ensure!(
            self.response.trim_end() == answer,
            "soak worker sent {:?}",
            self.response
        );
        Ok(())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if !matches!(self.process.try_wait(), Ok(Some(_))) {
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }
}

pub(crate) fn worker<E: Engine>(scenario: Scenario) -> Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut message = String::new();
    let replay = gameplay::soak_replay();
    let telemetry = scenarios::telemetry();
    let announce = |out: &mut io::StdoutLock<'_>, message| -> Result<()> {
        writeln!(out, "{message}")?;
        out.flush()?;
        Ok(())
    };
    let source = match scenario {
        Scenario::Gameplay => "gameplay-tick",
        Scenario::Telemetry => "telemetry-transform",
    };
    let host = match scenario {
        Scenario::Gameplay => HostApi::Gameplay,
        Scenario::Telemetry => HostApi::Basic,
    };
    announce(&mut output, "idle")?;
    while input.read_line(&mut message)? != 0 {
        match message.trim_end() {
            "quit" => return Ok(()),
            "start" => {}
            other => anyhow::bail!("unexpected soak command {other}"),
        }
        message.clear();
        E::with_script(E::workload(source), host, |call| {
            let mut request = || -> Result<()> {
                match scenario {
                    Scenario::Gameplay => {
                        replay.reset();
                        replay.grade(call)
                    }
                    Scenario::Telemetry => {
                        ensure!(
                            call(&telemetry.input)? == telemetry.expected,
                            "telemetry differs from oracle"
                        );
                        Ok(())
                    }
                }
            };
            request()?;
            announce(&mut output, "ready")?;
            while input.read_line(&mut message)? != 0 {
                match message.trim_end() {
                    "request" => {
                        request()?;
                        announce(&mut output, "checked")?;
                    }
                    "retire" => {
                        message.clear();
                        return Ok(());
                    }
                    other => anyhow::bail!("unexpected soak command {other}"),
                }
                message.clear();
            }
            Ok(())
        })?;
        announce(&mut output, "idle")?;
    }
    Ok(())
}

fn resident_bytes(pids: &[u32]) -> Result<u64> {
    pids.iter()
        .map(|pid| {
            let status = fs::read_to_string(format!("/proc/{pid}/status"))?;
            let line = status
                .lines()
                .find(|line| line.starts_with("VmRSS:"))
                .context("missing VmRSS")?;
            let kib: u64 = line
                .split_whitespace()
                .nth(1)
                .context("missing RSS value")?
                .parse()?;
            Ok(kib * 1024)
        })
        .sum()
}

#[derive(Default)]
struct Requests {
    latency: Vec<f64>,
    queue: Vec<f64>,
    late: usize,
}

fn drive(
    worker: &mut Worker,
    index: usize,
    count: usize,
    rate: usize,
    offered: usize,
    start: Instant,
    end: Instant,
) -> Result<Requests> {
    let mut result = Requests::default();
    for request in (index..offered).step_by(count) {
        let burst = 16;
        let (block, slot) = (request / burst, request % burst);
        // Densify each burst at the same long-run arrival rate. Round-robin assignment
        // staggers the worker deadlines and retains the same global arrival schedule.
        let scheduled_ns = ((block * burst * 4 + slot) as u64 * 1_000_000_000) / (rate as u64 * 4);
        let arrival = start + Duration::from_nanos(scheduled_ns);
        thread::sleep(arrival.saturating_duration_since(Instant::now()));
        let sent = Instant::now();
        if sent >= end {
            break;
        }
        worker.send("request")?;
        worker.expect("checked")?;
        let completed = Instant::now();
        if completed > end {
            result.late += 1;
        } else {
            result
                .latency
                .push((completed - arrival).as_secs_f64() * 1e9);
            result.queue.push((sent - arrival).as_secs_f64() * 1e9);
        }
    }
    Ok(result)
}

fn measure_pool(scenario: Scenario, count: usize, options: &Options) -> Result<ResultRow> {
    let mut workers: Vec<_> = (0..count)
        .map(|_| Worker::spawn(scenario))
        .collect::<Result<_>>()?;
    let pids: Vec<_> = workers.iter().map(|worker| worker.process.id()).collect();
    let idle = resident_bytes(&pids)?;
    for worker in &mut workers {
        worker.send("start")?;
    }
    for worker in &mut workers {
        worker.expect("ready")?;
    }
    let loaded = resident_bytes(&pids)?;

    let seconds = options.soak_seconds;
    let rate = options.soak_rate as usize;
    let offered = rate * seconds as usize;
    let start = Instant::now() + Duration::from_millis(50);
    let end = start + Duration::from_secs(seconds);
    let (resident_samples, totals) =
        thread::scope(|scope| -> Result<(Vec<ResidentSample>, Requests)> {
            let drivers: Vec<_> = workers
                .iter_mut()
                .enumerate()
                .map(|(index, worker)| {
                    scope.spawn(move || drive(worker, index, count, rate, offered, start, end))
                })
                .collect();
            let mut resident_samples = vec![ResidentSample {
                elapsed_ms: 0,
                resident_bytes: loaded,
            }];
            while Instant::now() < end {
                thread::sleep(
                    Duration::from_millis(200).min(end.saturating_duration_since(Instant::now())),
                );
                resident_samples.push(ResidentSample {
                    elapsed_ms: start.elapsed().as_millis(),
                    resident_bytes: resident_bytes(&pids)?,
                });
            }
            let mut totals = Requests::default();
            for driver in drivers {
                let result = driver
                    .join()
                    .map_err(|_| anyhow::anyhow!("soak driver panicked"))??;
                totals.latency.extend(result.latency);
                totals.queue.extend(result.queue);
                totals.late += result.late;
            }
            Ok((resident_samples, totals))
        })?;

    for worker in &mut workers {
        worker.send("retire")?;
    }
    for worker in &mut workers {
        worker.expect("idle")?;
    }
    let retired = resident_bytes(&pids)?;
    for worker in &mut workers {
        worker.send("start")?;
    }
    for worker in &mut workers {
        worker.expect("ready")?;
    }
    let restarted = resident_bytes(&pids)?;
    for worker in &mut workers {
        worker.stop()?;
    }
    let peak = resident_samples
        .iter()
        .map(|sample| sample.resident_bytes)
        .max()
        .unwrap_or(loaded);
    let completed = totals.latency.len();
    let distribution =
        |samples: Vec<f64>| (!samples.is_empty()).then(|| Distribution::new(samples));
    Ok(ResultRow {
        scenario,
        workers: count,
        seconds,
        offered_requests: offered,
        completed_requests: completed,
        completed_after_window: totals.late,
        completed_per_second: completed as f64 / seconds as f64,
        latency_ns: distribution(totals.latency),
        queue_delay_ns: distribution(totals.queue),
        idle_resident_bytes: idle,
        loaded_resident_bytes: loaded,
        peak_sampled_resident_bytes: peak,
        resident_samples,
        resident_bytes_after_retirement: retired,
        resident_bytes_after_restart: restarted,
    })
}

pub(crate) fn measure<E: Engine>(options: &Options) -> Result<Vec<ResultRow>> {
    let mut results = Vec::new();
    for scenario in [Scenario::Gameplay, Scenario::Telemetry] {
        for &workers in &options.soak_workers {
            results.push(
                measure_pool(scenario, usize::from(workers), options)
                    .with_context(|| format!("{} {} with {workers} VMs", E::ID, scenario.name()))?,
            );
        }
    }
    Ok(results)
}
