use super::{Profile, elapsed_ns, event_input, integer, rss};
use crate::{Engine, HostApi, gameplay};
use anyhow::{Result, ensure};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Instant,
};

const SLOT_BASE: i32 = 4096;
const TICKS: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entity {
    generation: i32,
    value: i32,
}

thread_local! {
    static ENTITIES: RefCell<Option<Vec<Entity>>> = const { RefCell::new(None) };
    static NATIVE_WRAPPERS: Rc<Cell<usize>> = Rc::new(Cell::new(0));
}

pub(crate) fn lookup(token: i32) -> Option<i32> {
    ENTITIES.with_borrow_mut(|entities| {
        let store = entities.as_mut()?;
        let (slot, generation) = (token % SLOT_BASE, token / SLOT_BASE);
        Some(match store.get_mut(slot as usize) {
            Some(entity) if entity.generation == generation => {
                entity.value += 1;
                entity.value
            }
            _ => -1,
        })
    })
}

/// A runtime-owned wrapper around a generation-tagged host entity reference.
pub struct NativeEntityHandle {
    token: i32,
    live: Rc<Cell<usize>>,
}

impl NativeEntityHandle {
    pub fn new(token: i32) -> Self {
        let live = NATIVE_WRAPPERS.with(Rc::clone);
        live.set(live.get() + 1);
        Self { token, live }
    }

    pub fn update(&self) -> i32 {
        lookup(self.token).unwrap_or(-1)
    }
}

impl Drop for NativeEntityHandle {
    fn drop(&mut self) {
        self.live.set(self.live.get() - 1);
    }
}

fn recycled(tick: usize, size: usize) -> impl Iterator<Item = (usize, i32)> {
    (0..8).map(move |offset| {
        (
            (tick * 7 + offset * 3) % size,
            (tick * 352 + offset * 53) as i32,
        )
    })
}

fn token(slot: usize, generation: i32) -> i32 {
    generation * SLOT_BASE + slot as i32
}

fn inputs(tokens: &[i32]) -> Vec<[i32; 3]> {
    tokens.iter().map(|&token| [token, 0, 0]).collect()
}

pub(super) fn measure<E: Engine>(samples: u32, warmups: u32) -> Result<Vec<Profile>> {
    let mut profiles = Vec::new();
    for size in [64, 1024] {
        let initial: Vec<_> = (0..size)
            .map(|slot| Entity {
                generation: 0,
                value: slot as i32,
            })
            .collect();
        let mut want = initial.clone();
        let mut all_tokens = Vec::new();
        let fixture: Vec<_> = (0..TICKS)
            .map(|tick| {
                let mut added = Vec::new();
                for (slot, value) in recycled(tick, size) {
                    want[slot].generation += 1;
                    want[slot].value = value;
                    added.push(token(slot, want[slot].generation));
                }
                all_tokens.extend_from_slice(&added);
                let trace: Vec<_> = all_tokens
                    .iter()
                    .map(|&token| {
                        let entity = &mut want[(token % SLOT_BASE) as usize];
                        if entity.generation != token / SLOT_BASE {
                            return (token, -1);
                        }
                        entity.value += 1;
                        (token, entity.value)
                    })
                    .collect();
                (
                    event_input(0, inputs(&added)),
                    event_input(0, inputs(&all_tokens)),
                    trace,
                    want.clone(),
                )
            })
            .collect();
        for (mode, source, native) in [
            ("tagged-ids", Some(E::workload("handle-lifetime")), false),
            ("native-objects", E::NATIVE_HANDLES, true),
        ] {
            let Some(source) = source else { continue };
            let base_rss = rss()?;
            let mut live = 0;
            let mut loaded_rss = 0;
            let mut timings = Vec::new();
            let result = E::with_script(
                source,
                if native {
                    HostApi::NativeHandles
                } else {
                    HostApi::Gameplay
                },
                |call| {
                    for pass in 0..samples + warmups {
                        ENTITIES.set(Some(initial.clone()));
                        if native {
                            gameplay::reset_command_trace(0);
                            ensure!(
                                integer(call(&event_input(-1, Vec::new()))?)? == 0,
                                "native handle reset failed"
                            );
                            gameplay::check_commands(&[])?;
                        }
                        for (tick, (new_handles, all_handles, trace, state)) in
                            fixture.iter().enumerate()
                        {
                            ENTITIES.with_borrow_mut(|data| {
                                let entities = data.as_mut().expect("installed entities");
                                for (slot, value) in recycled(tick, size) {
                                    entities[slot].generation += 1;
                                    entities[slot].value = value;
                                }
                            });
                            gameplay::reset_command_trace(trace.len());
                            let start = Instant::now();
                            let seen =
                                integer(call(if native { new_handles } else { all_handles })?)?;
                            let ns = elapsed_ns(start);
                            ensure!(seen as usize == trace.len(), "wrong handle count");
                            gameplay::check_commands(trace)?;
                            ensure!(
                                ENTITIES.with_borrow(|actual| actual.as_ref() == Some(state)),
                                "wrong entity mutations"
                            );
                            if pass >= warmups {
                                timings.push(ns);
                            }
                        }
                    }
                    live = NATIVE_WRAPPERS.with(|count| count.get());
                    loaded_rss = rss()?;
                    Ok(())
                },
            );
            ENTITIES.set(None);
            result?;
            let after = NATIVE_WRAPPERS.with(|count| count.get());
            ensure!(
                !native || (live >= all_tokens.len() && after == 0),
                "native handle wrapper lifetime differs from oracle"
            );
            let mut profile = Profile::new(mode, size);
            profile
                .counts
                .insert("pinned_handles", all_tokens.len() as u64);
            profile.counts.insert(
                "stale_updates_per_replay",
                fixture
                    .iter()
                    .map(|(_, _, trace, _)| {
                        trace.iter().filter(|(_, value)| *value < 0).count() as u64
                    })
                    .sum(),
            );
            profile.counts.insert("rss_before", base_rss);
            profile.counts.insert("rss_loaded", loaded_rss);
            profile.counts.insert("rss_after_unload", rss()?);
            if native {
                profile.counts.insert("wrappers_before_unload", live as u64);
                profile.counts.insert("wrappers_after_unload", after as u64);
            }
            profile.record("tick", timings);
            profiles.push(profile);
        }
    }
    if E::NATIVE_HANDLES.is_none() {
        profiles.push(Profile::unsupported(
            "native-objects",
            "no adapter-native host entity wrapper",
        ));
    }
    Ok(profiles)
}
