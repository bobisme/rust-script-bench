use super::{Profile, elapsed_ns, event_input, integer};
use crate::{Engine, HostApi, ScriptCall, gameplay};
use anyhow::{Result, ensure};
use std::time::Instant;

type Event = [i32; 3];
type Command = (i32, i32);

#[derive(Debug, PartialEq, Eq)]
struct Stage {
    handler: usize,
    commands: Vec<Command>,
    accepted: bool,
}

struct Tick<'a> {
    events: &'a [Event],
    filtered: bool,
    reject: Option<usize>,
    stages: Vec<Stage>,
    calls: usize,
    items: usize,
    state: &'a mut [i32; 64],
}

fn subscribes(handler: usize, event: Event) -> bool {
    event[0] as usize == handler % 4 + 1
}

trait Dispatch {
    fn tick(&mut self, tick: &mut Tick<'_>) -> Result<()>;
}

struct Empty;

impl Dispatch for Empty {
    fn tick(&mut self, _: &mut Tick<'_>) -> Result<()> {
        Ok(())
    }
}

struct Handler<'a> {
    earlier: &'a mut dyn Dispatch,
    call: &'a mut ScriptCall<'a>,
    id: usize,
}

impl Dispatch for Handler<'_> {
    fn tick(&mut self, tick: &mut Tick<'_>) -> Result<()> {
        self.earlier.tick(tick)?;
        let failure = tick.reject == Some(self.id);
        let input: Vec<_> = tick
            .events
            .iter()
            .copied()
            .filter(|&event| !tick.filtered || subscribes(self.id, event))
            .collect();
        if tick.filtered && input.is_empty() && !failure {
            return Ok(());
        }
        tick.calls += 1;
        tick.items += input.len();
        gameplay::reset_command_trace(input.len());
        let status = integer((self.call)(&event_input(
            (self.id as i32) * 2 + i32::from(failure),
            input,
        ))?)?;
        ensure!(
            (status == 0 && !failure) || (status == -1 && failure),
            "unexpected handler status {status}"
        );
        let commands = gameplay::staged_commands()?;
        if status == 0 {
            for &(worker, value) in &commands {
                let total = tick
                    .state
                    .get_mut(worker as usize)
                    .ok_or_else(|| anyhow::anyhow!("invalid worker"))?;
                *total += value;
            }
        }
        if !commands.is_empty() || failure {
            tick.stages.push(Stage {
                handler: self.id,
                commands,
                accepted: status == 0,
            });
        }
        Ok(())
    }
}

fn with_handlers<E: Engine, T>(
    id: usize,
    limit: usize,
    bytecode: Option<&[u8]>,
    earlier: &mut dyn Dispatch,
    run: &mut dyn FnMut(&mut dyn Dispatch) -> Result<T>,
) -> Result<T> {
    if id == limit {
        return run(earlier);
    }
    let next = |call: &mut ScriptCall<'_>| {
        let mut handler = Handler { earlier, call, id };
        with_handlers::<E, T>(id + 1, limit, bytecode, &mut handler, run)
    };
    match bytecode {
        Some(code) => E::with_bytecode(code, next),
        None => E::with_script(E::workload("mod-dispatch"), HostApi::Gameplay, next),
    }
}

pub(super) fn measure<E: Engine>(samples: u32, warmups: u32) -> Result<Vec<Profile>> {
    let mut events = gameplay::mod_events();
    events.push(vec![[1, 0, 17], [2, 1, 3], [3, 2, 5], [4, 3, 7]]);
    let events_count = events.len();
    // Stak can instantiate independently loaded handlers from the same program.
    let bytecode = E::SCORE_COMPILE_TIMEOUT_MS
        .map(|_| E::compile_script(E::workload("mod-dispatch"), HostApi::Gameplay))
        .transpose()?;
    let mut profiles = Vec::new();
    for modules in [1, 8, 32] {
        // Reject one handler on the synthetic final tick, after staging a command.
        let reject = modules / 2;
        let mut expected_state = [0; 64];
        let expected: Vec<Vec<_>> = events
            .iter()
            .enumerate()
            .map(|(i, events)| {
                let mut stages = Vec::new();
                for handler in 0..modules {
                    let commands: Vec<_> = events
                        .iter()
                        .filter(|event| event[0] == 1 + (handler % 4) as i32)
                        .map(|[kind, worker, value]| {
                            (*worker, (handler as i32 + 1) * 100 + kind * 10 + value)
                        })
                        .collect();
                    let accepted = i + 1 != events_count || handler != reject;
                    if accepted {
                        for &(worker, value) in &commands {
                            expected_state[worker as usize] += value;
                        }
                    }
                    if !commands.is_empty() || !accepted {
                        stages.push(Stage {
                            handler,
                            commands,
                            accepted,
                        });
                    }
                }
                stages
            })
            .collect();
        for (mode, filtered) in [("broadcast", false), ("host-filtered", true)] {
            let mut times = Vec::new();
            let mut recovery = Vec::new();
            let (mut calls, mut items) = (0, 0);
            with_handlers::<E, _>(0, modules, bytecode.as_deref(), &mut Empty, &mut |chain| {
                for pass in 0..samples + warmups {
                    let mut state = [0; 64];
                    for (i, events) in events.iter().enumerate() {
                        let mut tick = Tick {
                            events,
                            filtered,
                            reject: (i + 1 == expected.len()).then_some(reject),
                            stages: Vec::new(),
                            calls: 0,
                            items: 0,
                            state: &mut state,
                        };
                        let start = Instant::now();
                        chain.tick(&mut tick)?;
                        let ns = elapsed_ns(start);
                        ensure!(
                            tick.stages == expected[i],
                            "tick {i}: dispatch, command order, or rollback differs from oracle"
                        );
                        if pass >= warmups {
                            if tick.reject.is_some() {
                                recovery.push(ns);
                            } else {
                                times.push(ns);
                            }
                            calls += tick.calls;
                            items += tick.items;
                        }
                    }
                    ensure!(
                        state == expected_state,
                        "committed mod state differs from oracle"
                    );
                }
                Ok(())
            })?;
            let mut profile = Profile::new(mode, modules);
            profile.counts.insert("guest_calls", calls as u64);
            profile.counts.insert("events_marshaled", items as u64);
            profile
                .counts
                .insert("rejected_handlers", recovery.len() as u64);
            profile.record("tick", times);
            profile.record("rollback_tick", recovery);
            profiles.push(profile);
        }
    }
    Ok(profiles)
}
