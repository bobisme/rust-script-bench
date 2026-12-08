use anyhow::{Result, anyhow, ensure};
use script_bench::{
    Engine, HostApi, Items, Output, ScriptCall, host_audit, host_authorize, host_command,
    host_lookup, host_step, integer_result,
};
use steel::{
    rvals::SteelVal,
    steel_vm::{engine::Engine as Steel, register_fn::RegisterFn},
};

use std::{
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

struct SchemeEngine;

enum TimerCommand {
    Arm(Instant),
    Disarm,
    Stop,
}

struct Watchdog {
    commands: Sender<TimerCommand>,
    complete: Receiver<()>,
    thread: Option<JoinHandle<()>>,
}

impl Watchdog {
    fn new(set_interrupted: impl Fn(bool) + Send + 'static) -> Self {
        let (commands, receive) = mpsc::channel();
        let (respond, complete) = mpsc::channel();
        let thread = thread::spawn(move || {
            while let Ok(TimerCommand::Arm(deadline)) = receive.recv() {
                let remaining = deadline.saturating_duration_since(Instant::now());
                match receive.recv_timeout(remaining) {
                    Ok(TimerCommand::Disarm) => {}
                    Err(RecvTimeoutError::Timeout) => {
                        set_interrupted(true);
                        if !matches!(receive.recv(), Ok(TimerCommand::Disarm)) {
                            break;
                        }
                    }
                    _ => break,
                }
                set_interrupted(false);
                if respond.send(()).is_err() {
                    break;
                }
            }
        });
        Self {
            commands,
            complete,
            thread: Some(thread),
        }
    }

    fn call<T>(&self, invoke: impl FnOnce() -> T) -> Result<T> {
        self.commands
            .send(TimerCommand::Arm(Instant::now() + Duration::from_millis(2)))?;
        let result = invoke();
        self.commands.send(TimerCommand::Disarm)?;
        self.complete.recv()?;
        Ok(result)
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        let _ = self.commands.send(TimerCommand::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Engine for SchemeEngine {
    const ID: &'static str = "steel";
    const NAME: &'static str = "Scheme";
    const RUNTIME: &'static str = "Steel 0.8.3";
    const METER: Option<&'static str> = Some("Steel cooperative interrupt (2 ms wall clock)");
    const ENTRY: &'static str = "Define a top-level procedure (define (run n items) ...). The host passes items as a Scheme list of integers. Use the standard prelude.";
    const CALLBACK: &'static str = "(host-step item index)";

    script_bench::workloads!("scheme", "scm");

    fn with_script<T>(
        source: &str,
        host: HostApi,
        run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T> {
        let mut steel = Steel::new();
        steel.register_fn("host-step", host_step);
        if host.has_ledger() {
            steel.register_fn("host-authorize", host_authorize);
            steel.register_fn("host-audit", host_audit);
        }
        if host == HostApi::Gameplay {
            steel.register_fn("host-lookup", host_lookup);
            steel.register_fn("host-command", host_command);
        }
        steel
            .run(source.to_owned())
            .map_err(|error| anyhow!("{error}"))?;
        let entry = steel
            .extract_value("run")
            .map_err(|error| anyhow!("{error}"))?;
        ensure!(entry.is_function(), "run must be a procedure");
        let watchdog = (host == HostApi::MeteredLedger).then(|| {
            let controller = steel.get_thread_state_controller();
            Watchdog::new(move |interrupted| {
                if interrupted {
                    controller.interrupt();
                } else {
                    controller.resume();
                }
            })
        });
        run(&mut |input| {
            let list = |items: &[i32]| {
                SteelVal::ListV(items.iter().copied().map(SteelVal::from).collect())
            };
            let items = match &input.items {
                Items::Bytes { .. } => anyhow::bail!("no byte-buffer binding"),
                Items::Integers(items) => list(items),
                Items::Events(events) => {
                    SteelVal::ListV(events.iter().map(|event| list(event)).collect())
                }
                Items::FloatRows(rows) => SteelVal::ListV(
                    rows.iter()
                        .map(|row| {
                            SteelVal::ListV(row.iter().copied().map(SteelVal::NumV).collect())
                        })
                        .collect(),
                ),
                Items::TextRows(rows) => SteelVal::ListV(
                    rows.iter()
                        .map(|row| {
                            SteelVal::ListV(
                                row.iter()
                                    .map(|value| SteelVal::StringV(value.into()))
                                    .collect(),
                            )
                        })
                        .collect(),
                ),
            };
            if matches!(input.items, Items::TextRows(_)) {
                script_bench::input_ready();
            }
            let invoke = || {
                steel.call_function_with_args_from_mut_slice(
                    entry.clone(),
                    &mut [input.n.into(), items],
                )
            };
            let value = match &watchdog {
                Some(watchdog) => watchdog.call(invoke)?,
                None => invoke(),
            }
            .map_err(|error| anyhow!("{error}"))?;
            match input.items {
                Items::TextRows(_) => {
                    script_bench::output_ready();
                    read_rows(value, |field| match field {
                        SteelVal::StringV(value) => Ok(value.to_string()),
                        _ => Err(anyhow!("expected a string field")),
                    })
                    .map(Output::TextRows)
                }
                Items::FloatRows(_) => {
                    script_bench::vector_output(read_rows(value, |field| match field {
                        SteelVal::NumV(value) => Ok(*value),
                        SteelVal::IntV(value) => Ok(*value as f64),
                        _ => Err(anyhow!("expected a numeric field")),
                    })?)
                }
                _ => {
                    let value = match value {
                        SteelVal::IntV(value) => i32::try_from(value)?,
                        SteelVal::NumV(value) => integer_result(value)?,
                        _ => return Err(anyhow!("expected a 32-bit integer, got {value}")),
                    };
                    Ok(Output::Integer(value))
                }
            }
        })
    }
}

fn main() -> Result<()> {
    script_bench::run::<SchemeEngine>()
}

fn read_rows<T>(value: SteelVal, field: impl Fn(&SteelVal) -> Result<T>) -> Result<Vec<Vec<T>>> {
    let SteelVal::ListV(rows) = value else {
        return Err(anyhow!("expected a list of rows"));
    };
    rows.iter()
        .map(|row| {
            let SteelVal::ListV(row) = row else {
                return Err(anyhow!("expected a row"));
            };
            row.iter().map(&field).collect()
        })
        .collect()
}
