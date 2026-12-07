use crate::{Engine, HostApi, Input, Items, Output, gameplay, perf::Distribution};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{cell::RefCell, hint::black_box, time::Instant};

const SIDE: i32 = 100;
const RADIUS: i32 = 5;
const CENTER: [i32; 2] = [48, 52];

thread_local! {
    static SCENE: RefCell<Vec<[i32; 2]>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn lookup(id: i32, field: i32) -> i32 {
    if !(1..=2).contains(&field) {
        return -1;
    }
    SCENE.with_borrow(|scene| {
        scene
            .get(id as usize)
            .map_or(-1, |row| row[(field - 1) as usize])
    })
}

#[derive(Serialize)]
pub(crate) struct Profile {
    pub mode: &'static str,
    pub items_per_call: usize,
    pub commands_per_call: usize,
    pub ns: Distribution,
}

pub(crate) fn measure<E: Engine>(samples: u32, warmups: u32) -> Result<Vec<Profile>> {
    let scene: Vec<_> = (0..SIDE * SIDE)
        .map(|id| {
            let dx = id % SIDE - CENTER[0];
            let dy = id / SIDE - CENTER[1];
            let available = i32::from((id * 37 + id / 17) % 5 != 0);
            [dx * dx + dy * dy, available]
        })
        .collect();
    let row = |id: i32| {
        let [distance, available] = scene[id as usize];
        [id, distance, available]
    };
    // Grid access gives Rust the bounding-box candidates in the same ID order as a full scan.
    let candidates: Vec<_> = (CENTER[1] - RADIUS..=CENTER[1] + RADIUS)
        .flat_map(|y| (CENTER[0] - RADIUS..=CENTER[0] + RADIUS).map(move |x| y * SIDE + x))
        .collect();
    let expected: Vec<_> = scene
        .iter()
        .enumerate()
        .filter(|(_, [distance, available])| *distance <= RADIUS * RADIUS && *available == 1)
        .map(|(id, [distance, _])| (id as i32, 3000 + distance))
        .collect();
    let variants = [
        (
            "full-snapshot",
            scene.len(),
            Input {
                n: 0,
                items: Items::Events((0..SIDE * SIDE).map(row).collect()),
            },
        ),
        (
            "filtered-batch",
            candidates.len(),
            Input {
                n: 0,
                items: Items::Events(candidates.iter().copied().map(row).collect()),
            },
        ),
        (
            "entity-lookups",
            candidates.len(),
            Input {
                n: 1,
                items: Items::Integers(candidates),
            },
        ),
    ];
    SCENE.set(scene);
    let report = variants
        .into_iter()
        .map(|(mode, size, input)| {
            gameplay::reset_command_trace(expected.len());
            E::with_script(E::workload("entity-query"), HostApi::Gameplay, |call| {
                let check = |actual: Output| -> Result<()> {
                    ensure!(
                        actual == Output::Integer(expected.len() as i32),
                        "wrong command count"
                    );
                    gameplay::check_commands(&expected)
                };
                gameplay::check_commands(&[])?;
                for _ in 0..warmups {
                    gameplay::reset_command_trace(expected.len());
                    check(call(&input)?)?;
                }
                let mut times = Vec::new();
                for _ in 0..samples {
                    gameplay::reset_command_trace(expected.len());
                    let start = Instant::now();
                    let actual = call(black_box(&input))?;
                    times.push(start.elapsed().as_secs_f64() * 1e9);
                    check(actual)?;
                }
                Ok(Profile {
                    mode,
                    items_per_call: size,
                    commands_per_call: expected.len(),
                    ns: Distribution::new(times),
                })
            })
            .with_context(|| format!("entity-query {mode}"))
        })
        .collect();
    SCENE.set(Vec::new());
    report
}
