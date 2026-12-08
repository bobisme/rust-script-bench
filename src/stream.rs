use crate::{
    Engine, HostApi, Input, Items, ScriptCall,
    application::{Profile, elapsed_ns, event_input, integer},
    gameplay,
};
use anyhow::{Result, ensure};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    time::Instant,
};

type Event = [i32; 3];
type Alert = (i32, i32);
type StateSnapshot = BTreeMap<i32, (bool, BTreeSet<(i32, i32)>)>;
const TOKEN_BASE: i32 = 65_536;
const THRESHOLD: usize = 3;

#[derive(Default)]
struct Bucket {
    events: Vec<(i32, i32)>,
    hot: bool,
}

struct State {
    width: i32,
    watermark: i32,
    by_device: BTreeMap<i32, Bucket>,
    ordered_keys: Vec<i32>,
    invalid: bool,
}

thread_local! {
    static STREAM: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn reset(width: i32) {
    STREAM.set(Some(State {
        width,
        watermark: -1,
        by_device: BTreeMap::new(),
        ordered_keys: Vec::new(),
        invalid: false,
    }));
}

pub(crate) fn lookup(id: i32, field: i32) -> Option<i32> {
    STREAM.with_borrow(|state| {
        let state = state.as_ref()?;
        let bucket = state.by_device.get(&id);
        Some(match field {
            -1 => state.watermark,
            -2 => bucket.map_or(0, |bucket| {
                bucket
                    .events
                    .iter()
                    .filter(|(time, _)| *time <= state.watermark)
                    .count() as i32
            }),
            -3 => i32::from(bucket.is_some_and(|bucket| bucket.hot)),
            -4 => state.ordered_keys.get(id as usize).copied().unwrap_or(-1),
            -6 => state.by_device.len() as i32,
            i32::MIN..=-100 => i32::from(bucket.is_some_and(|bucket| {
                bucket
                    .events
                    .iter()
                    .any(|&(_, token)| -100 - field == token)
            })),
            _ => return None,
        })
    })
}

pub(crate) fn command(id: i32, value: i32) -> bool {
    STREAM.with_borrow_mut(|state| {
        let Some(state) = state else { return false };
        match id {
            -1 if value >= state.watermark => {
                state.watermark = value;
                state.ordered_keys.clear();
                for (&device, bucket) in &mut state.by_device {
                    bucket
                        .events
                        .retain(|&(time, _)| time > value - state.width);
                    state.ordered_keys.push(device);
                }
            }
            -2 if value == 0 => state
                .by_device
                .retain(|_, bucket| !bucket.events.is_empty()),
            i32::MIN..=-3 if value >= 0 => {
                let bucket = state.by_device.entry(-3 - id).or_default();
                if value <= 1 {
                    bucket.hot = value == 1;
                } else {
                    let time = (value - 2) / TOKEN_BASE;
                    let token = (value - 2) % TOKEN_BASE;
                    if time <= state.watermark
                        || bucket.events.iter().any(|&(_, prior)| token == prior)
                    {
                        state.invalid = true;
                    } else {
                        bucket.events.push((time, token));
                    }
                }
            }
            _ => state.invalid = true,
        }
        true
    })
}

struct Expected {
    alerts: Vec<Alert>,
    state: StateSnapshot,
    watermark: i32,
}

pub(crate) struct Replay {
    width: i32,
    batches: Vec<Input>,
    expected: Vec<Expected>,
}

impl Replay {
    fn new(width: i32, batches: Vec<Vec<Event>>) -> Self {
        // The reference derives window counts by scanning the accepted events.
        // It does not call the script's storage API.
        let mut accepted = BTreeMap::<(i32, i32), i32>::new();
        let mut hot = BTreeSet::new();
        let mut watermark = -1;
        let mut expected = Vec::new();
        for batch in &batches {
            let mut alerts = Vec::new();
            for &[device, time, token] in batch {
                if device == -1 {
                    watermark = time;
                    accepted.retain(|_, event_time| *event_time > time - width);
                    let mut counts = BTreeMap::<i32, usize>::new();
                    for (&(device, _), &event_time) in &accepted {
                        if event_time <= time {
                            *counts.entry(device).or_default() += 1;
                        }
                    }
                    let next: BTreeSet<_> = counts
                        .into_iter()
                        .filter_map(|(device, count)| (count >= THRESHOLD).then_some(device))
                        .collect();
                    alerts.extend(next.difference(&hot).map(|&device| (device, time)));
                    hot = next;
                } else if time > watermark {
                    accepted.entry((device, token)).or_insert(time);
                }
            }
            let mut state = StateSnapshot::new();
            for (&(device, token), &time) in &accepted {
                let entry = state
                    .entry(device)
                    .or_insert_with(|| (hot.contains(&device), BTreeSet::new()));
                entry.1.insert((time, token));
            }
            expected.push(Expected {
                alerts,
                state,
                watermark,
            });
        }
        Self {
            width,
            batches: batches
                .into_iter()
                .map(|events| event_input(width, events))
                .collect(),
            expected,
        }
    }

    fn run(
        &self,
        call: &mut ScriptCall<'_>,
        native: bool,
        mut timed: Option<&mut [Vec<f64>; 2]>,
    ) -> Result<()> {
        if native {
            gameplay::reset_command_trace(0);
            ensure!(
                integer(call(&event_input(0, Vec::new()))?)? == 0,
                "native reset must clear state"
            );
            gameplay::check_commands(&[])?;
        } else {
            reset(self.width);
        }
        let result = (|| {
            for (index, (input, expected)) in self.batches.iter().zip(&self.expected).enumerate() {
                gameplay::reset_command_trace(expected.alerts.len());
                let start = Instant::now();
                let keys = integer(call(input)?)?;
                let ns = elapsed_ns(start);
                ensure!(
                    keys as usize == expected.state.len(),
                    "batch {index}: live key count differs from oracle"
                );
                gameplay::check_commands(&expected.alerts)?;
                if !native {
                    STREAM.with_borrow(|state| -> Result<()> {
                        let state = state.as_ref().expect("active stream");
                        let actual = state
                            .by_device
                            .iter()
                            .map(|(&device, bucket)| {
                                (
                                    device,
                                    (bucket.hot, bucket.events.iter().copied().collect()),
                                )
                            })
                            .collect::<StateSnapshot>();
                        ensure!(
                            !state.invalid
                                && actual == expected.state
                                && state.watermark == expected.watermark,
                            "batch {index}: retained state differs from oracle"
                        );
                        Ok(())
                    })?;
                }
                if let Some(timings) = timed.as_deref_mut() {
                    let Items::Events(events) = &input.items else {
                        unreachable!()
                    };
                    timings[usize::from(events.iter().any(|event| event[0] == -1))].push(ns);
                }
            }
            Ok(())
        })();
        STREAM.set(None);
        result
    }

    pub(crate) fn grade(&self, call: &mut ScriptCall<'_>) -> Result<()> {
        self.run(call, false, None)
    }

    pub(crate) fn examples(&self) -> String {
        let mut output = format!("n = {}\n", self.width);
        for (batch, expected) in self.batches.iter().zip(&self.expected) {
            let Items::Events(events) = &batch.items else {
                unreachable!()
            };
            writeln!(
                output,
                "items = {events:?} -> {} live keys, alerts {:?}",
                expected.state.len(),
                expected.alerts
            )
            .expect("write to string");
        }
        output
    }
}

fn generated(keys: i32, rounds: i32, width: i32, seed: i32) -> Replay {
    let mut batches = Vec::new();
    for round in 0..rounds {
        let time = round * 5;
        let mut events = Vec::new();
        for index in 0..(keys / 12).clamp(8, 384) {
            let device = (round * 3751 + index * 83 + seed * 11) % keys;
            for (shift, delta) in [(0, 3), (1, 1), (2, 2), (3, 7)] {
                events.push([device, time + delta, round * 8 + shift]);
            }
            events.push([device, time + 1, round * 8 + 1]);
            if round > 0 {
                events.push([device, time - 1, round * 8 + 4]);
            }
        }
        batches.push(events);
        batches.push(vec![[-1, time + 4, 0]]);
    }
    batches.push(vec![[-1, rounds * 5 + width + 7, 0]]);
    Replay::new(width, batches)
}

pub(crate) fn agent_cases(public: bool) -> Vec<Replay> {
    let edge = |events| Replay::new(4, events);
    if public {
        return vec![
            edge(vec![
                vec![[0, 2, 0], [0, 0, 1], [0, 1, 2]],
                vec![[-1, 2, 0]],
                vec![[-1, 6, 0]],
            ]),
            edge(vec![
                vec![[1, 1, 3], [1, 1, 3], [1, 1, 4], [-1, 1, 0]],
                vec![[1, 1, 5], [1, 3, 6], [-1, 3, 0]],
            ]),
            edge(vec![
                vec![[8, 7, 0], [8, 2, 1], [8, 3, 2], [-1, 4, 0]],
                vec![[-1, 7, 0]],
            ]),
            edge(vec![
                vec![],
                vec![[-1, 0, 0]],
                vec![[0, 0, 0]],
                vec![[-1, 5, 0]],
            ]),
        ];
    }
    let mut cases = vec![
        edge(vec![
            vec![[3, 7, 5], [3, 6, 4], [1, 6, 0], [1, 6, 1], [1, 6, 2]],
            vec![[3, 7, 3], [-1, 7, 0]],
            vec![[-1, 10, 0]],
            vec![[-1, 11, 0]],
        ]),
        edge(vec![
            vec![[5, 1, 0], [5, 2, 1], [5, 3, 2], [-1, 3, 0]],
            vec![[-1, 7, 0], [5, 8, 3], [5, 8, 4], [5, 8, 5], [-1, 8, 0]],
        ]),
        edge(vec![
            vec![
                [-1, 2, 0],
                [7, 2, 1],
                [7, 3, 2],
                [7, 4, 3],
                [7, 10, 4],
                [-1, 4, 0],
            ],
            vec![[-1, 7, 0]],
            vec![[-1, 10, 0]],
        ]),
    ];
    cases
        .extend((0..24).map(|seed| generated(3 + seed % 19, 2 + seed % 5, 2 + seed % 9, seed + 1)));
    cases
}

pub(crate) fn measure<E: Engine>(samples: u32, warmups: u32) -> Result<Vec<Profile>> {
    let mut profiles = Vec::new();
    for keys in [128, 4096] {
        let replay = generated(keys, 32, 12, 17);
        let native = E::NATIVE_STREAM;
        for (mode, source) in [
            ("rust-state", Some(E::workload("stream-alerts"))),
            ("guest-state", native),
        ] {
            let Some(source) = source else { continue };
            let mut times = [Vec::new(), Vec::new()];
            E::with_script(source, HostApi::Gameplay, |call| {
                for _ in 0..warmups {
                    replay.run(call, mode == "guest-state", None)?;
                }
                for _ in 0..samples {
                    replay.run(call, mode == "guest-state", Some(&mut times))?;
                }
                Ok(())
            })?;
            let mut profile = Profile::new(mode, keys as usize);
            let [ingest, close] = times;
            let events = replay
                .batches
                .iter()
                .map(|batch| match &batch.items {
                    Items::Events(items) => items.iter().filter(|event| event[0] >= 0).count(),
                    _ => unreachable!(),
                })
                .sum::<usize>();
            let total_ns = ingest.iter().chain(&close).sum::<f64>();
            let expected = &replay.expected;
            profile.rates.insert(
                "events_per_second",
                events as f64 * f64::from(samples) * 1e9 / total_ns,
            );
            profile.counts.insert(
                "alerts_per_replay",
                expected.iter().map(|batch| batch.alerts.len() as u64).sum(),
            );
            profile.counts.insert(
                "peak_keys",
                expected
                    .iter()
                    .map(|batch| batch.state.len() as u64)
                    .max()
                    .unwrap_or(0),
            );
            profile.counts.insert(
                "keys_after_expiry",
                expected.last().map_or(0, |batch| batch.state.len() as u64),
            );
            profile.record("ingest_batch", ingest);
            profile.record("watermark_batch", close);
            profiles.push(profile);
        }
    }
    if E::NATIVE_STREAM.is_none() {
        profiles.push(Profile::unsupported(
            "guest-state",
            "no guest-state fixture for this adapter",
        ));
    }
    Ok(profiles)
}
