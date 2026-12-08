use crate::{
    Engine, HostAction, HostApi, Input, Items, Output, ScriptCall, authorize_value, gameplay,
    host_value, packages, print_json, trace_calls,
};
use anyhow::{Context, Result, ensure};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum Task {
    Inventory,
    MovingWindow,
    HostFilter,
    TransferLedger,
    WorkerDeparture,
    SnapshotMigration,
    PackageApiMigration,
    StreamAlerts,
}

impl Task {
    fn host(self) -> HostApi {
        match self {
            Self::TransferLedger => HostApi::Ledger,
            Self::WorkerDeparture | Self::StreamAlerts => HostApi::Gameplay,
            _ => HostApi::Basic,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::WorkerDeparture | Self::SnapshotMigration | Self::PackageApiMigration | Self::StreamAlerts => unreachable!("task has its own prompt"),
            Self::Inventory => "n is the capacity of an initially empty inventory. Read items in order as signed stock adjustments.
Skip zero adjustments. Accept a nonzero adjustment only if the resulting stock is in [0, n].
Rejected adjustments leave the stock alone. Return 101 * final stock + number accepted.
Capacity is nonnegative and there are at most 100 adjustments.",
            Self::MovingWindow => "n is a positive window width. Return the greatest sum of any contiguous window of exactly n
items. Items may be negative. If there is no full window, return 0.",
            Self::HostFilter => "n is a threshold. For each strictly positive item, call HOST(item, index) exactly once,
in input order, with the original zero-based index. Skip all other items without calling the callback.
Sum the callback results that are greater than or equal to the threshold, and return that sum.
The host defines the callback. An empty sum is 0.",
            Self::TransferLedger => "There are n accounts numbered 1 through n, each starting with balance 10.
Each event is a record [sender, recipient, amount], in that order. Process events in input order.
Skip an event if sender equals recipient, amount is zero or negative, or the sender has less
than amount in its current balance. Skipped events must make no host calls.
For every other event, call AUTHORIZE(sender, proposed) once, where proposed is the sender's
balance after the proposed debit. The callback returns 1 to approve and 0 to deny.
On denial, leave both balances unchanged and make no further call for the event.
On approval, debit the sender and credit the recipient, then call AUDIT(index, balance) once,
passing the event's original zero-based index and the recipient's balance after the credit.
Add the audit callback's return value to a running sum. It returns an integer from 0 to 100.
Return the audit sum plus the sum of account ID times ending balance over all accounts.
n is in [1, 8], both account IDs are valid, and there are at most 100 events.",
        }
    }

    fn cases(self, public: bool) -> Vec<Input> {
        if matches!(self, Self::TransferLedger) {
            return transfer_cases(public);
        }
        let fixtures: &[(i32, &[i32])] = match (self, public) {
            (Self::Inventory, true) => &[
                (3, &[2, 2, -1, 0, -3]),
                (0, &[1, 0, -1]),
                (4, &[4, -4, 4]),
                (6, &[]),
            ],
            (Self::MovingWindow, true) => &[
                (2, &[-8, -4, -7, -2]),
                (1, &[-4, 0, -1]),
                (4, &[2, -1]),
                (2, &[4, -4, 3, 7]),
            ],
            (Self::HostFilter, true) => &[
                (50, &[-3, 1, 0, 2, 1]),
                (0, &[8, 0, 2]),
                (100, &[-5, 6]),
                (20, &[]),
            ],
            (Self::Inventory, false) => &[(3, &[3, -4, -3, 0, 3, 1]), (5, &[-1, 0, -4]), (0, &[])],
            (Self::MovingWindow, false) => &[(1, &[]), (3, &[-1, -2, -3]), (2, &[-1, 2, -4, 3, 0])],
            (Self::HostFilter, false) => {
                &[(65, &[1, 0, 2]), (56, &[0, 0, -5, 1]), (20, &[0, -3, -1])]
            }
            (
                Self::TransferLedger
                | Self::WorkerDeparture
                | Self::SnapshotMigration
                | Self::PackageApiMigration
                | Self::StreamAlerts,
                _,
            ) => {
                unreachable!()
            }
        };
        let mut cases: Vec<_> = fixtures
            .iter()
            .map(|&(n, items)| Input {
                n,
                items: Items::Integers(items.to_vec()),
            })
            .collect();
        if public {
            return cases;
        }

        let mut state = 0xd1a5_efa3u32;
        let mut pick = |bound: u32| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state % bound) as i32
        };
        for index in 0..24 {
            let len = if index % 4 == 0 {
                2 + pick(8)
            } else {
                10 + pick(91)
            };
            let (n, min, spread) = match self {
                Self::Inventory => (pick(41), -20, 41),
                Self::MovingWindow => (1 + pick(len as u32 + 4), -100, 201),
                Self::HostFilter => (pick(102), -10, 31),
                Self::TransferLedger
                | Self::WorkerDeparture
                | Self::SnapshotMigration
                | Self::PackageApiMigration
                | Self::StreamAlerts => {
                    unreachable!()
                }
            };
            let items = Items::Integers((0..len).map(|_| min + pick(spread)).collect());
            cases.push(Input { n, items });
        }
        cases
    }

    fn expected(self, input: &Input) -> (i32, Vec<(HostAction, i32, i32)>) {
        let Items::Integers(items) = &input.items else {
            let Items::Events(events) = &input.items else {
                unreachable!()
            };
            return transfer_expected(input.n, events);
        };
        match self {
            Self::Inventory => {
                let mut stock = 0;
                let mut accepted = 0;
                for &change in items {
                    let next = stock + change;
                    if change != 0 && (0..=input.n).contains(&next) {
                        stock = next;
                        accepted += 1;
                    }
                }
                (101 * stock + accepted, vec![])
            }
            Self::MovingWindow => {
                let sum = items
                    .windows(input.n as usize)
                    .map(|window| window.iter().sum())
                    .max()
                    .unwrap_or(0);
                (sum, vec![])
            }
            Self::HostFilter => {
                let calls: Vec<_> = items
                    .iter()
                    .copied()
                    .enumerate()
                    .filter(|&(_, value)| value > 0)
                    .map(|(index, value)| (HostAction::Step, value, index as i32))
                    .collect();
                let sum = calls
                    .iter()
                    .map(|&(_, value, index)| host_value(value, index))
                    .filter(|&result| result >= input.n)
                    .sum();
                (sum, calls)
            }
            Self::TransferLedger
            | Self::WorkerDeparture
            | Self::SnapshotMigration
            | Self::PackageApiMigration
            | Self::StreamAlerts => {
                unreachable!()
            }
        }
    }
}

fn transfer_cases(public: bool) -> Vec<Input> {
    let fixtures: &[(i32, &[[i32; 3]])] = if public {
        &[
            (3, &[]),
            (2, &[[1, 2, 3], [2, 1, 4], [1, 1, 2], [1, 2, 20]]),
            (3, &[[1, 2, 8], [1, 3, 3], [2, 3, 15], [3, 1, 0]]),
            (2, &[[1, 2, 4], [1, 2, 4], [2, 1, 5], [2, 1, -2]]),
        ]
    } else {
        &[
            (1, &[[1, 1, 8], [1, 1, 0]]),
            (
                3,
                &[[1, 2, 10], [1, 3, 1], [2, 3, 18], [3, 1, 7], [1, 2, 9]],
            ),
            (
                8,
                &[[8, 1, 9], [2, 8, 6], [8, 3, 4], [1, 2, 16], [3, 2, 10]],
            ),
        ]
    };
    let mut cases: Vec<_> = fixtures
        .iter()
        .map(|&(n, events)| Input {
            n,
            items: Items::Events(events.to_vec()),
        })
        .collect();
    if !public {
        let mut state = 0x6ea7_b341u32;
        let mut pick = |bound: i32| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state % bound as u32) as i32
        };
        for round in 0..24 {
            let n = 2 + pick(7);
            let len = if round % 4 == 0 {
                pick(10)
            } else {
                10 + pick(91)
            };
            let events = (0..len)
                .map(|_| [1 + pick(n), 1 + pick(n), pick(24) - 3])
                .collect();
            cases.push(Input {
                n,
                items: Items::Events(events),
            });
        }
    }
    cases
}

pub(crate) fn transfer_expected(n: i32, events: &[[i32; 3]]) -> (i32, Vec<(HostAction, i32, i32)>) {
    let mut balances = vec![10; n as usize];
    let mut calls = Vec::new();
    let mut receipts = 0;
    for (index, &[sender, recipient, amount]) in events.iter().enumerate() {
        let debit = (sender - 1) as usize;
        let credit = (recipient - 1) as usize;
        if debit == credit || amount <= 0 || amount > balances[debit] {
            continue;
        }
        let proposed = balances[debit] - amount;
        calls.push((HostAction::Authorize, sender, proposed));
        if authorize_value(sender, proposed) == 0 {
            continue;
        }
        balances[debit] = proposed;
        balances[credit] += amount;
        let index = index as i32;
        calls.push((HostAction::Audit, index, balances[credit]));
        receipts += host_value(index, balances[credit]);
    }
    let weighted = (1..=n)
        .zip(balances)
        .map(|(account, balance)| account * balance)
        .sum::<i32>();
    (receipts + weighted, calls)
}

pub(crate) fn prompt<E: Engine>(task: Task, portable: bool) -> Result<()> {
    if matches!(task, Task::PackageApiMigration) {
        ensure!(E::HAS_PACKAGES, "{} has no in-memory package loader", E::ID);
        return packages::migration_prompt::<E>();
    }
    let (target, entry) = if portable {
        match E::NAME {
            "Scheme" => (
                "Scheme script".to_owned(),
                "Use R5RS core forms and standard procedures. Define a top-level procedure (define (run n items) ...). The host passes items as a Scheme list of exact integers.",
            ),
            "Lua" => (
                "Lua script".to_owned(),
                "Use standard Lua 5.1 syntax and library functions. Define a global function named run(n, items). The host passes items as a dense 1-based table of integers.",
            ),
            _ => anyhow::bail!("portable prompts are available for Scheme and Lua"),
        }
    } else {
        (format!("{} script for {}", E::NAME, E::RUNTIME), E::ENTRY)
    };
    if matches!(task, Task::WorkerDeparture) {
        return maintenance_prompt::<E>(&target, entry);
    }
    if matches!(task, Task::SnapshotMigration) {
        migration_prompt::<E>(&target, entry);
        return Ok(());
    }
    if matches!(task, Task::StreamAlerts) {
        stream_prompt::<E>(&target, &event_entry(entry));
        return Ok(());
    }
    let mut description = task.description().replace("HOST(item, index)", E::CALLBACK);
    let entry = if matches!(task, Task::TransferLedger) {
        let (authorize, audit) = match E::NAME {
            "Scheme" => (
                "(host-authorize sender proposed)",
                "(host-audit index balance)",
            ),
            "Wren" => (
                "Host.authorize(sender, proposed)",
                "Host.audit(index, balance)",
            ),
            _ => (
                "host_authorize(sender, proposed)",
                "host_audit(index, balance)",
            ),
        };
        description = description
            .replace("AUTHORIZE(sender, proposed)", authorize)
            .replace("AUDIT(index, balance)", audit);
        event_entry(entry)
    } else {
        entry.to_owned()
    };
    println!(
        "Write one self-contained {target}. Return only the source code.\n\n{}\n\n{entry}\nThe host passes n as an integer. Return a signed 32-bit integer. Use no I/O or external dependencies.",
        description,
    );
    if matches!(task, Task::HostFilter) {
        println!(
            "Use the supplied host callback. It returns an integer from 0 through 100 inclusive."
        );
    }
    println!("\nExamples");
    for input in task.cases(true) {
        let expected = task.expected(&input).0;
        match input.items {
            Items::Integers(items) => println!("n = {}, items = {items:?} -> {expected}", input.n),
            Items::Events(events) => println!("n = {}, items = {events:?} -> {expected}", input.n),
            Items::TextRows(_) | Items::FloatRows(_) | Items::Bytes { .. } => unreachable!(),
        }
    }
    Ok(())
}

fn event_entry(entry: &str) -> String {
    entry
        .replace("list of exact integers", "list of three-integer lists")
        .replace("list of integers", "list of three-integer lists")
        .replace("List of integers", "List of three-integer Lists")
        .replace("Array of numbers", "Array of three-number Arrays")
        .replace("array of integers", "array of three-integer arrays")
        .replace("vector of integers", "vector of three-integer vectors")
        .replace(
            "table of integers",
            "table of dense 1-based three-integer tables",
        )
}

fn stream_prompt<E: Engine>(target: &str, entry: &str) {
    let (lookup, command) = match E::NAME {
        "Scheme" => ("(host-lookup id field)", "(host-command id value)"),
        "Wren" => ("Host.lookup(id, field)", "Host.command(id, value)"),
        _ => ("host_lookup(id, field)", "host_command(id, value)"),
    };
    println!("Write one self-contained {target}. Return only the source code.

{entry}
n is the positive width of an event-time window. A sequence of batches calls the same procedure on the same stream.
Each record is [device, timestamp, token]. Device IDs and timestamps are nonnegative and tokens are in 0..65535.
Device -1 is a watermark record with its new time in the second field. Watermarks never go backward.
Within a batch, process records in order. The initial watermark is -1.

An error event is late when its time is at or below the current watermark. Drop late events
and repeated tokens for the same device while their original event is retained. Keep future
events. On each watermark W, expire events with time <= W - n. For each device in ascending
ID order, count events in (W - n, W]. A device is hot when that count is at least 3.
Emit one alert when it changes from cold to hot, then store the new hot flag.
Remove empty devices after the watermark. Return the number of retained devices after the batch.

Use the host store. In the following API, LOOKUP means {lookup} and COMMAND means {command}.
- LOOKUP(0, -1) gets the current watermark.
- LOOKUP(device, -100 - token) is 1 if the token is retained, 0 otherwise.
- COMMAND(-3 - device, 2 + 65536 * time + token) stores an accepted event.
- COMMAND(-1, W) advances the watermark, expires old events, and snapshots the sorted device IDs.
- LOOKUP(0, -6) returns the device count. During watermark processing, LOOKUP(index, -4)
  returns the device at the zero-based index of the snapshot.
- LOOKUP(device, -2) gives its visible window count. LOOKUP(device, -3) gives its old hot flag.
- COMMAND(device, W) emits an alert. COMMAND(-3 - device, flag) stores the new hot flag, 0 or 1.
- COMMAND(-2, 0) drops empty devices after you update the flags.

Do not call the host during script loading. Use no I/O or external dependencies.
Each example starts with an empty host store.");
    for replay in crate::stream::agent_cases(true) {
        print!("\n{}", replay.examples());
    }
}

fn maintenance_prompt<E: Engine>(target: &str, entry: &str) -> Result<()> {
    let entry = event_entry(entry);
    let (lookup, command) = match E::NAME {
        "Scheme" => (
            "(host-lookup worker field)",
            "(host-command worker command)",
        ),
        "Wren" => (
            "Host.lookup(worker, field)",
            "Host.command(worker, command)",
        ),
        _ => (
            "host_lookup(worker, field)",
            "host_command(worker, command)",
        ),
    };
    let starter = gameplay::departure_starter::<E>()?;
    println!("Update the following {target}. Return the complete revised source code only.

{entry}
The host calls run once per tick with n equal to the zero-based tick number and items in arrival order.
Each event is [kind, worker, value]. Workers are numbered from zero. Job IDs and delivery amounts are in [1, 99].
The supplied callback {lookup} reads the current pending job when field is 0 (0 means none).
The supplied callback {command} applies a command immediately and returns 0. A later event in the same tick sees the updated state.

Existing events
- Kind 1 requests scheduling job value. Emit value if the worker has no pending job.
- Kind 2 delivers value units. Emit 1000 + value if the worker has a pending job.
- Kind 3 is a timer for job value. Emit 2000 + value only if that job is still pending. This clears the pending job.

Add kind 4, worker departure. Its value is 0. When the worker has a pending job, emit one command equal to the negated pending job ID.
This clears only that worker's pending job. A departure with no pending job emits nothing, including repeated departures.
A later assignment can reuse the worker ID. Preserve other behavior, process events in order, and return 0 on each tick.
Use no I/O or external dependencies.

Starter source

{starter}

Examples. The right-hand lists contain the ordered (worker, command) pairs.");
    for replay in gameplay::agent_cases(true) {
        print!("{}", replay.examples());
    }
    Ok(())
}

fn migration_prompt<E: Engine>(target: &str, entry: &str) {
    let entry = entry
        .replace("list of exact integers", "list of string lists")
        .replace("list of integers", "list of string lists")
        .replace("List of integers", "List of string Lists")
        .replace("Array of numbers", "Array of string Arrays")
        .replace("array of integers", "array of string arrays")
        .replace("vector of integers", "vector of string vectors")
        .replace("table of integers", "table of dense 1-based string tables");
    let starter = E::workload("text-identity");
    println!("Update the following {target}. Return the complete revised source code only.

{entry}
The first argument is the checkpoint version, as an integer, and the second is the ordered collection of worker records.
For version 2, each record has [worker_id, pending_job, stock, priority]. Return those records unchanged.
For version 1, each record has [worker_id, pending_job, stock]. Add a fourth string field, \"none\" if pending_job is the string \"0\", otherwise \"normal\".
Preserve all existing fields, record order, and the exact strings. Return a native nested sequence of strings for both versions.
An empty checkpoint returns an empty sequence. Versions are 1 or 2. Use no I/O or external dependencies.

Starter source

{starter}Examples");
    for (input, expected) in crate::scenarios::migration_cases(true) {
        let (Items::TextRows(rows), Output::TextRows(result)) = (&input.items, expected) else {
            unreachable!()
        };
        println!("version = {}, rows = {rows:?} -> {result:?}", input.n);
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", tag = "status", content = "detail")]
enum Outcome {
    Pass,
    LoadError(String),
    RuntimeError(String),
    WrongAnswer(String),
    CallbackMismatch(String),
    Timeout,
    Crash(String),
}

#[derive(Serialize)]
struct CaseResult {
    case: usize,
    #[serde(flatten)]
    outcome: Outcome,
}

#[derive(Serialize)]
struct Score {
    adapter: &'static str,
    engine: &'static str,
    runtime: &'static str,
    task: String,
    cases: &'static str,
    timeout_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    compile_timeout_ms: Option<u64>,
    passed: usize,
    total: usize,
    all_passed: bool,
    results: Vec<CaseResult>,
}

pub(crate) fn score<E: Engine>(
    task: Task,
    script: &Path,
    public: bool,
    timeout_ms: u64,
    json: bool,
) -> Result<()> {
    if matches!(task, Task::PackageApiMigration) {
        ensure!(E::HAS_PACKAGES, "{} has no in-memory package loader", E::ID);
    }
    let source =
        fs::read_to_string(script).with_context(|| format!("read {}", script.display()))?;
    // Every worker grades the same snapshot even if the original is edited.
    let dir = tempfile::tempdir()?;
    let snapshot = dir.path().join("submission");
    fs::write(&snapshot, source)?;
    let executable = env::current_exe()?;
    let (submission, compile_failure) = if let Some(timeout) = E::SCORE_COMPILE_TIMEOUT_MS {
        let bytecode = dir.path().join("bytecode");
        let output = dir.path().join("compile-result");
        let mut command = Command::new(&executable);
        command
            .arg("score-compile")
            .arg(&snapshot)
            .arg(&bytecode)
            .arg(&output)
            .arg("--host")
            .arg(
                task.host()
                    .to_possible_value()
                    .expect("visible host API")
                    .get_name(),
            );
        let outcome = run_worker(command, &output, timeout)?;
        (
            bytecode,
            (!matches!(outcome, Outcome::Pass)).then_some(outcome),
        )
    } else {
        (snapshot, None)
    };
    let task_name = task
        .to_possible_value()
        .expect("visible task")
        .get_name()
        .to_owned();
    let total = match task {
        Task::WorkerDeparture => gameplay::agent_cases(public).len(),
        Task::SnapshotMigration => crate::scenarios::migration_cases(public).len(),
        Task::PackageApiMigration => packages::migration_cases(public).len(),
        Task::StreamAlerts => crate::stream::agent_cases(public).len(),
        _ => task.cases(public).len(),
    };
    let mut results = Vec::with_capacity(total);

    for case in 0..total {
        let outcome = if let Some(outcome) = &compile_failure {
            outcome.clone()
        } else {
            let output = dir.path().join(case.to_string());
            let mut command = Command::new(&executable);
            command
                .arg("score-case")
                .arg(&task_name)
                .arg(&submission)
                .arg(&output)
                .arg(case.to_string());
            if public {
                command.arg("--public");
            }
            run_worker(command, &output, timeout_ms)?
        };
        results.push(CaseResult {
            case: case + 1,
            outcome,
        });
    }

    let passed = results
        .iter()
        .filter(|case| matches!(case.outcome, Outcome::Pass))
        .count();
    let report = Score {
        adapter: E::ID,
        engine: E::NAME,
        runtime: E::RUNTIME,
        task: task_name,
        cases: if public { "public" } else { "held-back" },
        timeout_ms,
        compile_timeout_ms: E::SCORE_COMPILE_TIMEOUT_MS,
        passed,
        total,
        all_passed: passed == total,
        results,
    };
    if json {
        return print_json(&report);
    }
    println!(
        "{} ({}) · {} · {} cases · {passed}/{total} passed",
        report.engine, report.runtime, report.task, report.cases
    );
    for case in report.results {
        if !matches!(case.outcome, Outcome::Pass) {
            println!(
                "case {}  {}",
                case.case,
                serde_json::to_string(&case.outcome)?
            );
        }
    }
    Ok(())
}

fn run_worker(mut command: Command, output: &Path, timeout_ms: u64) -> Result<Outcome> {
    let start = Instant::now();
    let timeout = Duration::from_millis(timeout_ms);
    let mut worker = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    loop {
        if let Some(status) = worker.try_wait()? {
            return Ok(if status.success() {
                fs::read(output)
                    .context("read worker result")
                    .and_then(|data| serde_json::from_slice(&data).context("decode worker result"))
                    .unwrap_or_else(|error| Outcome::Crash(error.to_string()))
            } else {
                Outcome::Crash(status.to_string())
            });
        }
        let remaining = timeout.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            // The process may exit between try_wait and kill.
            let _ = worker.kill();
            worker.wait()?;
            return Ok(Outcome::Timeout);
        }
        thread::sleep(remaining.min(Duration::from_millis(2)));
    }
}

pub(crate) fn score_compile<E: Engine>(
    script: &Path,
    bytecode: &Path,
    output: &Path,
    host: HostApi,
) -> Result<()> {
    let source = fs::read_to_string(script)?;
    let verdict = match E::compile_script(&source, host) {
        Ok(bytes) => {
            fs::write(bytecode, bytes)?;
            Outcome::Pass
        }
        Err(error) => Outcome::LoadError(format!("{error:#}")),
    };
    fs::write(output, serde_json::to_vec(&verdict)?)?;
    Ok(())
}

pub(crate) fn score_case<E: Engine>(
    task: Task,
    script: &Path,
    output: &Path,
    case: usize,
    public: bool,
) -> Result<()> {
    if matches!(task, Task::StreamAlerts) {
        let cases = crate::stream::agent_cases(public);
        let replay = cases.get(case).context("unknown stream case")?;
        gameplay::reset_command_trace(0);
        let verdict = evaluate::<E>(script, task.host(), |call| {
            Ok(
                match gameplay::check_commands(&[]).and_then(|()| replay.grade(call)) {
                    Ok(()) => Outcome::Pass,
                    Err(error) => Outcome::WrongAnswer(if public {
                        format!("{error:#}")
                    } else {
                        "stream alerts, live keys, or retained state differ from oracle".into()
                    }),
                },
            )
        })?;
        fs::write(output, serde_json::to_vec(&verdict)?)?;
        return Ok(());
    }
    if matches!(task, Task::PackageApiMigration) {
        let cases = packages::migration_cases(public);
        let input = *cases.get(case).context("unknown package case")?;
        let submission = fs::read_to_string(script)?;
        let verdict = match packages::grade_migration::<E>(&submission, input) {
            Ok(()) => Outcome::Pass,
            Err(error) => Outcome::WrongAnswer(if public {
                format!("{error:#}")
            } else {
                "package output or provider calls differ from oracle".into()
            }),
        };
        fs::write(output, serde_json::to_vec(&verdict)?)?;
        return Ok(());
    }
    if matches!(task, Task::WorkerDeparture) {
        let cases = gameplay::agent_cases(public);
        let replay = cases.get(case).context("unknown case")?;
        replay.reset();
        let verdict = evaluate::<E>(script, task.host(), |call| {
            Ok(
                match replay.verify_loaded().and_then(|_| replay.grade(call)) {
                    Ok(()) => Outcome::Pass,
                    Err(error) => Outcome::WrongAnswer(if public {
                        format!("{error:#}")
                    } else {
                        "tick output, commands, or world state differ from oracle".into()
                    }),
                },
            )
        })?;
        fs::write(output, serde_json::to_vec(&verdict)?)?;
        return Ok(());
    }
    if matches!(task, Task::SnapshotMigration) {
        let cases = crate::scenarios::migration_cases(public);
        let (input, expected) = cases.get(case).context("unknown case")?;
        let (verdict, callbacks) = trace_calls(1, || {
            evaluate::<E>(script, task.host(), |call| {
                Ok(match call(input) {
                    Err(error) => Outcome::RuntimeError(error.to_string()),
                    Ok(actual) if actual == *expected => Outcome::Pass,
                    Ok(actual) => Outcome::WrongAnswer(if public {
                        format!("expected {expected:?}, got {actual:?}")
                    } else {
                        "migrated snapshot differs from oracle".into()
                    }),
                })
            })
        });
        let mut verdict = verdict?;
        if matches!(verdict, Outcome::Pass) && !callbacks.is_empty() {
            verdict = Outcome::CallbackMismatch("migration unexpectedly called the host".into());
        }
        fs::write(output, serde_json::to_vec(&verdict)?)?;
        return Ok(());
    }
    let cases = task.cases(public);
    let input = cases.get(case).context("unknown case")?;
    let (expected, expected_calls) = task.expected(input);
    // Record calls during script loading as well as inside the entry point.
    let (verdict, actual_calls) = trace_calls(expected_calls.len() + 1, || {
        evaluate::<E>(script, task.host(), |call| {
            Ok(match call(input) {
                Err(error) => Outcome::RuntimeError(error.to_string()),
                Ok(actual) if actual != Output::Integer(expected) => {
                    let detail = if public {
                        format!("expected {expected}, got {actual:?}")
                    } else {
                        "result differs from oracle".into()
                    };
                    Outcome::WrongAnswer(detail)
                }
                Ok(_) => Outcome::Pass,
            })
        })
    });
    let verdict = verdict?;
    let verdict = if matches!(verdict, Outcome::Pass) && actual_calls != expected_calls {
        let detail = if public {
            if matches!(task, Task::TransferLedger) {
                format!("expected calls {expected_calls:?}, recorded {actual_calls:?}")
            } else {
                let pairs = |calls: &[(HostAction, i32, i32)]| {
                    calls.iter().map(|&(_, a, b)| (a, b)).collect::<Vec<_>>()
                };
                format!(
                    "expected calls {:?}, recorded {:?}",
                    pairs(&expected_calls),
                    pairs(&actual_calls)
                )
            }
        } else {
            "callback arguments, order, or count differ from oracle".into()
        };
        Outcome::CallbackMismatch(detail)
    } else {
        verdict
    };
    fs::write(output, serde_json::to_vec(&verdict)?)?;
    Ok(())
}

fn evaluate<E: Engine>(
    script: &Path,
    host: HostApi,
    run: impl FnOnce(&mut ScriptCall<'_>) -> Result<Outcome>,
) -> Result<Outcome> {
    let verdict = if E::SCORE_COMPILE_TIMEOUT_MS.is_some() {
        E::with_bytecode(&fs::read(script)?, run)
    } else {
        E::with_script(&fs::read_to_string(script)?, host, run)
    };
    Ok(verdict.unwrap_or_else(|error| Outcome::LoadError(error.to_string())))
}
