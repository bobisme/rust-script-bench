use crate::{Engine, HostApi, Input, Items, Output, ScriptCall, perf::Distribution, scenarios};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{cell::RefCell, hint::black_box, time::Instant};

type Event = [i32; 3];
type Command = (i32, i32);

const ASSIGN: i32 = 1;
const DELIVERY: i32 = 2;
const TIMER: i32 = 3;
const DEPARTURE: i32 = 4;
const DELIVER: i32 = 1000;
const FINISH: i32 = 2000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Worker {
    pending: i32,
    stock: i32,
    completed: i32,
}

#[derive(Clone, Default)]
struct World {
    workers: Vec<Worker>,
    commands: Vec<Command>,
    command_limit: usize,
    overflow: bool,
}

thread_local! {
    static WORLD: RefCell<World> = const { RefCell::new(World {
        workers: Vec::new(), commands: Vec::new(), command_limit: 0, overflow: false,
    }) };
}

pub fn host_lookup(worker: i32, field: i32) -> i32 {
    if field < 0
        && let Some(value) = crate::application::lookup(worker, field)
    {
        return value;
    }
    WORLD.with_borrow(|world| match (world.workers.get(worker as usize), field) {
        (Some(worker), 0) => worker.pending,
        _ => crate::query::lookup(worker, field),
    })
}

pub fn host_command(worker: i32, command: i32) -> i32 {
    if worker < 0 && crate::application::command(worker, command) {
        return 0;
    }
    WORLD.with_borrow_mut(|world| {
        if world.commands.len() == world.command_limit {
            world.overflow = true;
            return;
        }
        world.commands.push((worker, command));
        if let Some(state) = world.workers.get_mut(worker as usize) {
            match command {
                1..=99 => state.pending = command,
                -99..=-1 => state.pending = 0,
                1001..=1099 => state.stock += command - DELIVER,
                2001..=2099 => {
                    state.pending = 0;
                    state.completed += 1;
                }
                _ => {}
            }
        }
    });
    0
}

fn reset(workers: usize, events: usize) {
    WORLD.with_borrow_mut(|world| {
        world.workers.clear();
        world.workers.resize(workers, Worker::default());
        world.commands.clear();
        world.command_limit = events + 1;
        world.commands.reserve(events + 1);
        world.overflow = false;
    });
}

pub(crate) fn reset_command_trace(limit: usize) {
    reset(0, limit);
}

pub(crate) fn check_commands(expected: &[Command]) -> Result<()> {
    WORLD.with_borrow(|world| {
        ensure!(
            !world.overflow && world.commands == expected,
            "host commands differ from oracle"
        );
        Ok(())
    })
}

pub(crate) fn staged_commands() -> Result<Vec<Command>> {
    WORLD.with_borrow(|world| {
        ensure!(!world.overflow, "host command trace overflowed");
        Ok(world.commands.clone())
    })
}

fn input(tick: usize, items: Vec<Event>) -> Input {
    Input {
        n: tick as i32,
        items: Items::Events(items),
    }
}

struct Tick {
    batch: Input,
    singles: Vec<Input>,
    commands: Vec<Command>,
}

pub(crate) struct Replay {
    workers: usize,
    ticks: Vec<Tick>,
    events: usize,
    final_state: Vec<Worker>,
}

impl Replay {
    fn new(workers: usize, ticks: Vec<Vec<Event>>) -> Self {
        let events = ticks.iter().map(Vec::len).sum();
        let mut state = vec![Worker::default(); workers];
        let ticks = ticks
            .into_iter()
            .enumerate()
            .map(|(tick, events)| {
                let mut commands = Vec::new();
                for &[kind, worker, value] in &events {
                    let entry = &mut state[worker as usize];
                    let command = match kind {
                        ASSIGN if entry.pending == 0 => {
                            entry.pending = value;
                            value
                        }
                        DELIVERY if entry.pending != 0 => {
                            entry.stock += value;
                            DELIVER + value
                        }
                        TIMER if entry.pending == value => {
                            entry.completed += 1;
                            entry.pending = 0;
                            FINISH + value
                        }
                        DEPARTURE if entry.pending != 0 => -std::mem::take(&mut entry.pending),
                        _ => continue,
                    };
                    commands.push((worker, command));
                }
                Tick {
                    singles: events
                        .iter()
                        .map(|&event| input(tick, vec![event]))
                        .collect(),
                    batch: input(tick, events),
                    commands,
                }
            })
            .collect();
        Self {
            workers,
            ticks,
            events,
            final_state: state,
        }
    }

    pub(crate) fn reset(&self) {
        reset(self.workers, self.events);
    }

    pub(crate) fn verify_loaded(&self) -> Result<()> {
        WORLD.with_borrow(|world| {
            ensure!(
                world.commands.is_empty() && !world.overflow,
                "script emitted a command during load"
            );
            Ok(())
        })
    }

    pub(crate) fn grade(&self, call: &mut ScriptCall<'_>) -> Result<()> {
        self.run(call, Dispatch::Batch, None)
    }

    fn run(
        &self,
        call: &mut ScriptCall<'_>,
        dispatch: Dispatch,
        mut samples: Option<&mut Vec<f64>>,
    ) -> Result<()> {
        let mut previous = 0;
        for (index, tick) in self.ticks.iter().enumerate() {
            let inputs = match dispatch {
                Dispatch::Batch => std::slice::from_ref(&tick.batch),
                Dispatch::PerEvent => &tick.singles,
            };
            let start = samples.as_ref().map(|_| Instant::now());
            let mut returned_zero = true;
            for input in inputs {
                returned_zero &= black_box(
                    call(black_box(input)).with_context(|| format!("tick {index} failed"))?,
                ) == Output::Integer(0);
            }
            if let (Some(samples), Some(start)) = (samples.as_deref_mut(), start) {
                samples.push(start.elapsed().as_secs_f64() * 1e9);
            }
            ensure!(returned_zero, "tick {index} must return 0");
            previous = WORLD.with_borrow(|world| {
                let actual = &world.commands[previous..];
                ensure!(
                    !world.overflow && actual == tick.commands,
                    "tick {index}: expected commands {:?}, got {actual:?}",
                    tick.commands
                );
                Ok::<_, anyhow::Error>(world.commands.len())
            })?;
        }
        WORLD.with_borrow(|world| {
            ensure!(
                world.workers == self.final_state,
                "final world state differs"
            );
            Ok(())
        })
    }

    pub(crate) fn examples(&self) -> String {
        let mut text = format!("{} workers\n", self.workers);
        for (i, tick) in self.ticks.iter().enumerate() {
            use std::fmt::Write;
            let Items::Events(events) = &tick.batch.items else {
                unreachable!()
            };
            writeln!(text, "  tick {i} {events:?} -> {:?}", tick.commands).unwrap();
        }
        text
    }
}

pub(crate) fn agent_cases(public: bool) -> Vec<Replay> {
    let replay = |ticks| Replay::new(3, ticks);
    if public {
        return vec![
            replay(vec![vec![[ASSIGN, 0, 7]], vec![], vec![[DEPARTURE, 0, 0]]]),
            replay(vec![vec![
                [DEPARTURE, 1, 0],
                [ASSIGN, 1, 9],
                [DEPARTURE, 1, 0],
                [DEPARTURE, 1, 0],
            ]]),
            replay(vec![
                vec![[ASSIGN, 0, 7], [ASSIGN, 1, 8]],
                vec![[DEPARTURE, 0, 0], [DELIVERY, 1, 2], [TIMER, 1, 8]],
            ]),
            replay(vec![
                vec![[ASSIGN, 2, 9], [TIMER, 2, 9]],
                vec![[DEPARTURE, 2, 0], [ASSIGN, 2, 5]],
            ]),
        ];
    }
    let mut cases = vec![
        replay(vec![vec![], vec![[DEPARTURE, 2, 0]], vec![]]),
        replay(vec![
            vec![[ASSIGN, 2, 13], [DELIVERY, 2, 6], [ASSIGN, 0, 32]],
            vec![],
            vec![[DEPARTURE, 2, 0], [DEPARTURE, 2, 0], [TIMER, 2, 13]],
            vec![
                [ASSIGN, 2, 7],
                [TIMER, 2, 13],
                [TIMER, 0, 32],
                [DEPARTURE, 2, 0],
            ],
        ]),
        replay(vec![vec![
            [ASSIGN, 0, 5],
            [DEPARTURE, 0, 0],
            [ASSIGN, 0, 8],
            [DELIVERY, 0, 3],
            [TIMER, 0, 8],
        ]]),
    ];
    cases.extend((0..24).map(|seed| generated(3 + seed % 5, 13 + seed % 9, seed as u32 + 1)));
    cases
}

fn generated(workers: usize, ticks: usize, seed: u32) -> Replay {
    let mut state = seed;
    let mut pick = |bound: u32| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 8) % bound
    };
    let mut last_job = vec![1; workers];
    let ticks = (0..ticks)
        .map(|tick| {
            let count = match tick % 37 {
                11 | 12 => workers,
                0 | 1 | 7 => 0,
                _ => pick(7) as usize,
            };
            (0..count)
                .map(|_| {
                    let worker = pick(workers as u32) as usize;
                    let (kind, value) = match pick(8) {
                        0..=2 => {
                            let job = 1 + pick(99) as i32;
                            last_job[worker] = job;
                            (ASSIGN, job)
                        }
                        3 | 4 => (DELIVERY, 1 + pick(12) as i32),
                        5 => (TIMER, last_job[worker]),
                        _ => (DEPARTURE, 0),
                    };
                    [kind, worker as i32, value]
                })
                .collect()
        })
        .collect();
    Replay::new(workers, ticks)
}

pub(crate) fn soak_replay() -> Replay {
    generated(16, 16, 0xa43d_cd82)
}

pub(crate) fn mod_events() -> Vec<Vec<Event>> {
    generated(64, 256, 0xa43d_cd82)
        .ticks
        .into_iter()
        .map(|tick| match tick.batch.items {
            Items::Events(events) => events,
            _ => unreachable!(),
        })
        .collect()
}

pub(crate) fn departure_starter<E: Engine>() -> Result<String> {
    let lines: Vec<_> = E::workload("gameplay-tick").lines().collect();
    let marker = |label| -> Result<usize> {
        let mut hits = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.ends_with(label));
        let first = hits
            .next()
            .with_context(|| format!("missing source marker {label}"))?;
        ensure!(hits.next().is_none(), "duplicate source marker {label}");
        Ok(first.0)
    };
    let start = marker("Begin worker departure")?;
    let end = marker("End worker departure")?;
    ensure!(
        start + 1 < end,
        "empty or reversed worker-departure source block"
    );
    Ok(lines[..start]
        .iter()
        .chain(&lines[end + 1..])
        .copied()
        .collect::<Vec<_>>()
        .join("\n"))
}

#[derive(Serialize)]
pub(crate) struct ReloadTiming {
    pub reject_ns: Distribution,
    pub rollback_ns: Distribution,
    pub fallback_tick_ns: Distribution,
    pub activation_ns: Distribution,
    pub swap_tick_ns: Distribution,
}

pub(crate) fn hot_reload<E: Engine>(samples: u32) -> Result<ReloadTiming> {
    let old_source = departure_starter::<E>()?;
    let candidate = E::workload("gameplay-tick");
    let migration = E::workload("snapshot-migration");
    let (mut reject, mut rollback, mut fallback, mut activation, mut swap) =
        (vec![], vec![], vec![], vec![], vec![]);
    let initial_events = (0..64)
        .flat_map(|worker| [[ASSIGN, worker, worker + 1], [DELIVERY, worker, 2]])
        .collect();
    let initial = input(0, initial_events);
    let fallback_tick = input(1, vec![[DEPARTURE, 0, 0], [DELIVERY, 0, 5]]);
    let candidate_tick = input(2, vec![[DEPARTURE, 0, 0], [TIMER, 1, 2]]);
    let followup = input(3, vec![[ASSIGN, 0, 9], [DEPARTURE, 0, 0]]);
    let elapsed = |start: Instant| start.elapsed().as_secs_f64() * 1e9;
    for _ in 0..samples {
        reset(64, 256);
        E::with_script(&old_source, HostApi::Gameplay, |old| {
            ensure!(
                old(&initial)? == Output::Integer(0),
                "old policy failed initial tick"
            );
            let before = WORLD.with_borrow(|world| (world.workers.clone(), world.commands.len()));
            ensure!(
                before
                    .0
                    .iter()
                    .enumerate()
                    .all(|(i, worker)| worker.pending == i as i32 + 1 && worker.stock == 2),
                "old policy did not prepare the expected world"
            );
            let start = Instant::now();
            let mut entered = false;
            let failed = E::with_script("(", HostApi::Gameplay, |_| {
                entered = true;
                Ok(())
            });
            reject.push(elapsed(start));
            ensure!(
                failed.is_err() && !entered,
                "invalid candidate unexpectedly loaded"
            );
            WORLD.with_borrow(|world| ensure_world_unchanged(world, &before))?;

            let start = Instant::now();
            let staged = WORLD.with_borrow(Clone::clone);
            let incompatible = E::with_script(&old_source, HostApi::Gameplay, |trial| {
                ensure!(
                    trial(&candidate_tick)? == Output::Integer(0),
                    "candidate tick returned an invalid status"
                );
                WORLD.with_borrow(|world| {
                    ensure!(
                        world.commands[before.1..] == [(1, 2002)],
                        "incompatible probe did not stage its expected partial change"
                    );
                    Ok(world.workers[0].pending == 0)
                })
            });
            WORLD.with_borrow_mut(|world| *world = staged);
            ensure!(
                !incompatible?,
                "incompatible policy unexpectedly passed its activation probe"
            );
            WORLD.with_borrow(|world| ensure_world_unchanged(world, &before))?;
            rollback.push(elapsed(start));

            let start = Instant::now();
            let result = old(&fallback_tick)?;
            fallback.push(elapsed(start));
            ensure!(result == Output::Integer(0), "fallback did not complete");
            WORLD.with_borrow(|world| {
                ensure!(
                    world.workers[0].pending == 1
                        && world.workers[0].stock == 7
                        && world.commands[before.1..] == [(0, 1005)],
                    "fallback did not retain the active old policy and state"
                );
                Ok(())
            })?;

            let start = Instant::now();
            let legacy_rows = WORLD.with_borrow(|world| {
                world
                    .workers
                    .iter()
                    .enumerate()
                    .map(|(id, worker)| {
                        vec![
                            id.to_string(),
                            worker.pending.to_string(),
                            worker.stock.to_string(),
                        ]
                    })
                    .collect()
            });
            let (snapshot, expected) = scenarios::migration_case(1, legacy_rows);
            let migrated = E::with_script(migration, HostApi::Basic, |call| call(&snapshot))?;
            ensure!(
                migrated == expected,
                "migration differs from the checkpoint oracle"
            );
            let Output::TextRows(rows) = migrated else {
                unreachable!()
            };
            let next_workers = rows
                .iter()
                .map(|row| {
                    Ok(Worker {
                        pending: row[1].parse()?,
                        stock: row[2].parse()?,
                        completed: 0,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            let checkpoint = WORLD.with_borrow_mut(|world| {
                (
                    std::mem::replace(&mut world.workers, next_workers),
                    world.commands.len(),
                )
            });
            let switched = E::with_script(candidate, HostApi::Gameplay, |new| {
                activation.push(elapsed(start));
                let result = new(&candidate_tick)?;
                swap.push(elapsed(start));
                WORLD.with_borrow(|world| {
                    ensure!(
                        result == Output::Integer(0)
                            && world.commands[checkpoint.1..] == [(0, -1), (1, 2002)]
                            && world.workers[0].stock == 7
                            && world.workers[0].pending == 0
                            && world.workers[1].stock == 2
                            && world.workers[1].completed == 1,
                        "replacement did not preserve and update pending work"
                    );
                    Ok(())
                })?;
                ensure!(
                    new(&followup)? == Output::Integer(0),
                    "replacement failed subsequent tick"
                );
                WORLD.with_borrow(|world| {
                    ensure!(
                        world.commands[checkpoint.1 + 2..] == [(0, 9), (0, -9)],
                        "replacement did not remain active"
                    );
                    Ok(())
                })
            });
            if switched.is_err() {
                WORLD.with_borrow_mut(|world| {
                    world.workers = checkpoint.0;
                    world.commands.truncate(checkpoint.1);
                    world.overflow = false;
                });
            }
            switched
        })?;
    }
    Ok(ReloadTiming {
        reject_ns: Distribution::new(reject),
        rollback_ns: Distribution::new(rollback),
        fallback_tick_ns: Distribution::new(fallback),
        activation_ns: Distribution::new(activation),
        swap_tick_ns: Distribution::new(swap),
    })
}

fn ensure_world_unchanged(world: &World, checkpoint: &(Vec<Worker>, usize)) -> Result<()> {
    ensure!(
        world.workers == checkpoint.0 && world.commands.len() == checkpoint.1 && !world.overflow,
        "candidate changed the active world before acceptance"
    );
    Ok(())
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Dispatch {
    Batch,
    PerEvent,
}

#[derive(Serialize)]
pub(crate) struct TickTiming {
    dispatch: Dispatch,
    ticks: usize,
    events: usize,
    median_ns_per_tick: f64,
    p99_ns_per_tick: f64,
    events_per_second: f64,
}

impl TickTiming {
    pub(crate) fn print(&self) {
        let mode = match self.dispatch {
            Dispatch::Batch => "one call per tick",
            Dispatch::PerEvent => "one call per event",
        };
        println!(
            "gameplay-tick ({mode}): {:.0} ns p50, {:.0} ns p99, {:.0} events/s ({} ticks)",
            self.median_ns_per_tick, self.p99_ns_per_tick, self.events_per_second, self.ticks,
        );
    }
}

pub(crate) fn measure<E: Engine>(samples: u32, warmups: u32) -> Result<Vec<TickTiming>> {
    let replay = generated(64, 256, 0xa43d_cd82);
    let source = E::workload("gameplay-tick");
    [Dispatch::Batch, Dispatch::PerEvent]
        .into_iter()
        .map(|dispatch| {
            replay.reset();
            E::with_script(source, HostApi::Gameplay, |call| {
                replay.verify_loaded()?;
                for _ in 0..warmups {
                    replay.reset();
                    replay.run(call, dispatch, None)?;
                }
                let mut times = Vec::with_capacity(samples as usize * replay.ticks.len());
                for _ in 0..samples {
                    replay.reset();
                    replay.run(call, dispatch, Some(&mut times))?;
                }
                let events = samples as usize * replay.events;
                let total_ns = times.iter().sum::<f64>();
                times.sort_unstable_by(f64::total_cmp);
                let count = times.len();
                Ok(TickTiming {
                    dispatch,
                    ticks: count,
                    events,
                    median_ns_per_tick: (times[(count - 1) / 2] + times[count / 2]) / 2.0,
                    p99_ns_per_tick: times[(count * 99).div_ceil(100) - 1],
                    events_per_second: 1e9 * events as f64 / total_ns,
                })
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_rejects_reordered_commands_with_the_same_world_state() {
        let replay = Replay::new(2, vec![vec![[ASSIGN, 0, 5], [ASSIGN, 1, 9]]]);
        replay.reset();
        let result = replay.grade(&mut |_| {
            host_command(1, 9);
            host_command(0, 5);
            Ok(Output::Integer(0))
        });
        WORLD.with_borrow(|world| assert_eq!(world.workers, replay.final_state));
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("expected commands")
        );
    }

    #[test]
    fn departure_clears_pending_work_across_idle_ticks() -> Result<()> {
        let replay = Replay::new(
            1,
            vec![
                vec![[ASSIGN, 0, 5]],
                vec![],
                vec![
                    [DEPARTURE, 0, 0],
                    [DEPARTURE, 0, 0],
                    [ASSIGN, 0, 9],
                    [TIMER, 0, 5],
                ],
            ],
        );
        for dispatch in [Dispatch::Batch, Dispatch::PerEvent] {
            replay.reset();
            replay.run(
                &mut |input| {
                    let Items::Events(events) = &input.items else {
                        unreachable!()
                    };
                    for &[kind, worker, value] in events {
                        let pending = host_lookup(worker, 0);
                        match (kind, pending) {
                            (ASSIGN, 0) => {
                                host_command(worker, value);
                            }
                            (DEPARTURE, pending) if pending != 0 => {
                                host_command(worker, -pending);
                            }
                            _ => {}
                        }
                    }
                    Ok(Output::Integer(0))
                },
                dispatch,
                None,
            )?;
        }
        Ok(())
    }
}
