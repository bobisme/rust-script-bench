use crate::{Engine, HostApi, gameplay, perf::Distribution, scenarios};
use anyhow::{Context, Result, ensure};
use clap::{Args, ValueEnum};
use serde::Serialize;
use std::{
    env, fs,
    io::{self, BufRead, BufReader, BufWriter, Write},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::mpsc::{self, Receiver, SyncSender},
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

#[derive(Clone, Copy, Serialize, serde::Deserialize, ValueEnum)]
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

#[derive(Serialize, serde::Deserialize)]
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

#[derive(Serialize, serde::Deserialize)]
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
    let announce = |out: &mut io::StdoutLock<'_>, message| -> Result<()> {
        writeln!(out, "{message}")?;
        out.flush()?;
        Ok(())
    };
    announce(&mut output, "idle")?;
    while input.read_line(&mut message)? != 0 {
        match message.trim_end() {
            "quit" => return Ok(()),
            "start" => {}
            other => anyhow::bail!("unexpected soak command {other}"),
        }
        message.clear();
        with_requests::<E, _>(scenario, |request| {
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

fn with_requests<E: Engine, T>(
    scenario: Scenario,
    run: impl FnOnce(&mut dyn FnMut() -> Result<()>) -> Result<T>,
) -> Result<T> {
    let replay = gameplay::soak_replay();
    let telemetry = scenarios::telemetry();
    let (source, host) = match scenario {
        Scenario::Gameplay => ("gameplay-tick", HostApi::Gameplay),
        Scenario::Telemetry => ("telemetry-transform", HostApi::Basic),
    };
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
        run(&mut request)
    })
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

#[derive(Clone, Copy)]
struct Window {
    count: usize,
    rate: usize,
    offered: usize,
    start: Instant,
    end: Instant,
}

impl Window {
    fn new(count: usize, rate: usize, seconds: u64) -> Self {
        let start = Instant::now() + Duration::from_millis(50);
        Self {
            count,
            rate,
            offered: rate * seconds as usize,
            start,
            end: start + Duration::from_secs(seconds),
        }
    }
}

fn drive(mut invoke: impl FnMut() -> Result<()>, index: usize, window: Window) -> Result<Requests> {
    let mut result = Requests::default();
    for request in (index..window.offered).step_by(window.count) {
        let burst = 16;
        let (block, slot) = (request / burst, request % burst);
        // Densify each burst at the same long-run arrival rate. Round-robin assignment
        // staggers the worker deadlines and retains the same global arrival schedule.
        let scheduled_ns =
            ((block * burst * 4 + slot) as u64 * 1_000_000_000) / (window.rate as u64 * 4);
        let arrival = window.start + Duration::from_nanos(scheduled_ns);
        thread::sleep(arrival.saturating_duration_since(Instant::now()));
        let sent = Instant::now();
        if sent >= window.end {
            break;
        }
        invoke()?;
        let completed = Instant::now();
        if completed > window.end {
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

impl Requests {
    fn extend(&mut self, result: Self) {
        self.latency.extend(result.latency);
        self.queue.extend(result.queue);
        self.late += result.late;
    }
}

fn sample_rss(window: Window, pids: &[u32], loaded: u64) -> Result<Vec<ResidentSample>> {
    let mut samples = vec![ResidentSample {
        elapsed_ms: 0,
        resident_bytes: loaded,
    }];
    while Instant::now() < window.end {
        thread::sleep(
            Duration::from_millis(200).min(window.end.saturating_duration_since(Instant::now())),
        );
        samples.push(ResidentSample {
            elapsed_ms: window.start.elapsed().as_millis(),
            resident_bytes: resident_bytes(pids)?,
        });
    }
    Ok(samples)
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
    let window = Window::new(count, options.soak_rate as usize, seconds);
    let (resident_samples, totals) =
        thread::scope(|scope| -> Result<(Vec<ResidentSample>, Requests)> {
            let drivers: Vec<_> = workers
                .iter_mut()
                .enumerate()
                .map(|(index, worker)| {
                    scope.spawn(move || {
                        drive(
                            || {
                                worker.send("request")?;
                                worker.expect("checked")
                            },
                            index,
                            window,
                        )
                    })
                })
                .collect();
            let resident_samples = sample_rss(window, &pids, loaded)?;
            let mut totals = Requests::default();
            for driver in drivers {
                let result = driver
                    .join()
                    .map_err(|_| anyhow::anyhow!("soak driver panicked"))??;
                totals.extend(result);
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
    Ok(result_row(
        scenario,
        seconds,
        window,
        totals,
        resident_samples,
        [idle, loaded, retired, restarted],
    ))
}

fn result_row(
    scenario: Scenario,
    seconds: u64,
    window: Window,
    totals: Requests,
    resident_samples: Vec<ResidentSample>,
    [idle, loaded, retired, restarted]: [u64; 4],
) -> ResultRow {
    let peak = resident_samples
        .iter()
        .map(|sample| sample.resident_bytes)
        .max()
        .unwrap_or(loaded);
    let completed = totals.latency.len();
    let distribution =
        |samples: Vec<f64>| (!samples.is_empty()).then(|| Distribution::new(samples));
    ResultRow {
        scenario,
        workers: window.count,
        seconds,
        offered_requests: window.offered,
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
    }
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

#[derive(Serialize)]
pub(crate) struct PoolReport {
    processes: Vec<ResultRow>,
    threads: Vec<ResultRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    threads_unsupported: Option<&'static str>,
}

impl PoolReport {
    pub(crate) fn print(&self) {
        for (name, rows) in [("processes", &self.processes), ("threads", &self.threads)] {
            if !rows.is_empty() {
                println!("worker-pool {name}");
                for row in rows {
                    row.print();
                }
            }
        }
        if let Some(reason) = self.threads_unsupported {
            println!("worker-pool threads: unsupported ({reason})");
        }
    }
}

pub(crate) fn compare<E: Engine>(options: &Options) -> Result<PoolReport> {
    let processes = measure::<E>(options)?;
    let mut threads = Vec::new();
    if !E::PROCESS_GLOBAL {
        for p in &processes {
            let output = Command::new(env::current_exe()?)
                .args([
                    "thread-pool-sample",
                    p.scenario.name(),
                    &p.workers.to_string(),
                    &p.seconds.to_string(),
                    &options.soak_rate.to_string(),
                ])
                .output()?;
            ensure!(
                output.status.success(),
                "thread pool failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            threads
                .push(serde_json::from_slice(&output.stdout).context("decode thread pool result")?);
        }
    }
    Ok(PoolReport {
        processes,
        threads,
        threads_unsupported: E::PROCESS_GLOBAL
            .then_some("current adapter initializes a process-global VM on one thread"),
    })
}

enum ThreadCommand {
    Load,
    Drive(Window),
    Retire,
    Quit,
}

enum ThreadResponse {
    Idle,
    Ready,
    Completed(Requests),
}

struct ThreadWorker {
    send: SyncSender<ThreadCommand>,
    reply: Receiver<ThreadResponse>,
}

fn serve_thread<E: Engine>(
    index: usize,
    scenario: Scenario,
    input: Receiver<ThreadCommand>,
    output: SyncSender<ThreadResponse>,
) -> Result<()> {
    output.send(ThreadResponse::Idle)?;
    while let Ok(ThreadCommand::Load) = input.recv() {
        with_requests::<E, _>(scenario, |request| {
            output.send(ThreadResponse::Ready)?;
            loop {
                match input.recv()? {
                    ThreadCommand::Drive(window) => {
                        let results = drive(&mut *request, index, window)?;
                        output.send(ThreadResponse::Completed(results))?;
                    }
                    ThreadCommand::Retire => return Ok(()),
                    ThreadCommand::Load | ThreadCommand::Quit => {
                        anyhow::bail!("unexpected thread worker command")
                    }
                }
            }
        })?;
        output.send(ThreadResponse::Idle)?;
    }
    Ok(())
}

pub(crate) fn thread_sample<E: Engine>(
    scenario: Scenario,
    count: usize,
    seconds: u64,
    rate: usize,
) -> Result<ResultRow> {
    ensure!(
        !E::PROCESS_GLOBAL && (1..=32).contains(&count) && seconds > 0 && rate > 0,
        "invalid threaded pool configuration"
    );
    let pids = [std::process::id()];
    thread::scope(|scope| {
        let mut handles = Vec::new();
        let mut workers = Vec::new();
        for index in 0..count {
            let (send, input) = mpsc::sync_channel(1);
            let (output, reply) = mpsc::sync_channel(1);
            handles.push(thread::Builder::new().spawn_scoped(scope, move || {
                serve_thread::<E>(index, scenario, input, output)
            })?);
            workers.push(ThreadWorker { send, reply });
        }
        for worker in &workers {
            ensure!(
                matches!(worker.reply.recv()?, ThreadResponse::Idle),
                "thread worker did not report idle"
            );
        }
        let idle = resident_bytes(&pids)?;
        for worker in &workers {
            worker.send.send(ThreadCommand::Load)?;
        }
        for worker in &workers {
            ensure!(
                matches!(worker.reply.recv()?, ThreadResponse::Ready),
                "thread worker did not prepare"
            );
        }
        let loaded = resident_bytes(&pids)?;
        let window = Window::new(count, rate, seconds);
        for worker in &workers {
            worker.send.send(ThreadCommand::Drive(window))?;
        }
        let samples = sample_rss(window, &pids, loaded)?;
        let mut totals = Requests::default();
        for worker in &workers {
            let ThreadResponse::Completed(requests) = worker.reply.recv()? else {
                anyhow::bail!("thread worker did not complete")
            };
            totals.extend(requests);
            worker.send.send(ThreadCommand::Retire)?;
        }
        for worker in &workers {
            ensure!(
                matches!(worker.reply.recv()?, ThreadResponse::Idle),
                "thread worker did not retire"
            );
        }
        let retired = resident_bytes(&pids)?;
        for worker in &workers {
            worker.send.send(ThreadCommand::Load)?;
        }
        for worker in &workers {
            ensure!(
                matches!(worker.reply.recv()?, ThreadResponse::Ready),
                "thread worker did not restart"
            );
        }
        let restarted = resident_bytes(&pids)?;
        for worker in &workers {
            worker.send.send(ThreadCommand::Retire)?;
            ensure!(
                matches!(worker.reply.recv()?, ThreadResponse::Idle),
                "thread worker did not return to idle"
            );
            worker.send.send(ThreadCommand::Quit)?;
        }
        for handle in handles {
            handle
                .join()
                .map_err(|_| anyhow::anyhow!("thread worker panicked"))??;
        }
        Ok(result_row(
            scenario,
            seconds,
            window,
            totals,
            samples,
            [idle, loaded, retired, restarted],
        ))
    })
}
