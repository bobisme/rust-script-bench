use crate::{
    CallbackTrace, Engine, HostAction, Input, Items, ScriptCall, TRACE, authorize_value,
    host_value, print_json,
};
use anyhow::{Context, Result};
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
}

impl Task {
    fn uses_events(self) -> bool {
        matches!(self, Self::TransferLedger)
    }

    fn description(self) -> &'static str {
        match self {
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
        if self.uses_events() {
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
            (Self::TransferLedger, _) => unreachable!(),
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
                Self::TransferLedger => unreachable!(),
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
            Self::TransferLedger => unreachable!(),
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

fn transfer_expected(n: i32, events: &[[i32; 3]]) -> (i32, Vec<(HostAction, i32, i32)>) {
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
    let mut description = task.description().replace("HOST(item, index)", E::CALLBACK);
    let entry = if task.uses_events() {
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
        }
    }
    Ok(())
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
            .arg(&output);
        if task.uses_events() {
            command.arg("--events");
        }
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
    let total = task.cases(public).len();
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
    events: bool,
) -> Result<()> {
    let source = fs::read_to_string(script)?;
    let verdict = match E::compile_script(&source, events) {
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
    let cases = task.cases(public);
    let input = cases.get(case).context("unknown case")?;
    let (expected, expected_calls) = task.expected(input);
    // Record calls during script loading as well as inside the entry point.
    TRACE.with_borrow_mut(|trace| {
        *trace = Some(CallbackTrace {
            limit: expected_calls.len() + 1,
            calls: Vec::new(),
        });
    });
    let evaluate = |call: &mut ScriptCall<'_>| {
        Ok(match call(input) {
            Err(error) => Outcome::RuntimeError(error.to_string()),
            Ok(actual) if actual != expected => {
                let detail = if public {
                    format!("expected {expected}, got {actual}")
                } else {
                    "result differs from oracle".into()
                };
                Outcome::WrongAnswer(detail)
            }
            Ok(_) => Outcome::Pass,
        })
    };
    let verdict = if E::SCORE_COMPILE_TIMEOUT_MS.is_some() {
        E::with_bytecode(&fs::read(script)?, evaluate)
    } else {
        E::with_script(&fs::read_to_string(script)?, task.uses_events(), evaluate)
    }
    .unwrap_or_else(|error| Outcome::LoadError(error.to_string()));
    let actual_calls = TRACE
        .with_borrow_mut(Option::take)
        .expect("active trace")
        .calls;
    let verdict = if matches!(verdict, Outcome::Pass) && actual_calls != expected_calls {
        let detail = if public {
            if task.uses_events() {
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
