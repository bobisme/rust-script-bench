use crate::{Engine, HostApi, Output, ScriptCall, perf::Distribution, scenarios};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{cell::Cell, hint::black_box, time::Instant};

#[derive(Clone, Copy, Default)]
struct Stamps {
    input_ready: Option<Instant>,
    output_ready: Option<Instant>,
}

thread_local! {
    static STAMPS: Cell<Option<Stamps>> = const { Cell::new(None) };
}

pub fn input_ready() {
    STAMPS.with(|slot| {
        if let Some(mut stamps) = slot.get() {
            stamps.input_ready = Some(Instant::now());
            slot.set(Some(stamps));
        }
    });
}

pub fn output_ready() {
    STAMPS.with(|slot| {
        if let Some(mut stamps) = slot.get() {
            stamps.output_ready = Some(Instant::now());
            slot.set(Some(stamps));
        }
    });
}

#[derive(Serialize)]
pub(crate) struct Profile {
    pub script: &'static str,
    pub rows: usize,
    pub end_to_end_ns: Distribution,
    pub input_ns: Distribution,
    pub script_ns: Distribution,
    pub output_ns: Distribution,
}

pub(crate) fn measure<E: Engine>(samples: u32, warmups: u32) -> Result<Vec<Profile>> {
    let mut profiles = Vec::new();
    for rows in [1, 32, 512] {
        let case = scenarios::telemetry_rows(rows);
        let crate::Items::TextRows(input_rows) = &case.input.items else {
            unreachable!()
        };
        let identity = Output::TextRows(input_rows.clone());
        for (script, expected) in [
            ("text-identity", &identity),
            ("telemetry-transform", &case.expected),
        ] {
            let profile = E::with_script(E::workload(script), HostApi::Basic, |call| {
                let invoke = |call: &mut ScriptCall<'_>| call(black_box(&case.input));
                let check = |actual: Output| -> Result<()> {
                    ensure!(&actual == expected, "structured output differs from oracle");
                    Ok(())
                };
                for _ in 0..warmups {
                    for _ in 0..8 {
                        check(invoke(call)?)?;
                    }
                }
                let (mut total, mut input, mut guest, mut output) =
                    (Vec::new(), Vec::new(), Vec::new(), Vec::new());
                for _ in 0..samples {
                    let start = Instant::now();
                    let actual = invoke(call)?;
                    total.push(start.elapsed().as_secs_f64() * 1e9);
                    check(actual)?;
                }
                // Phase timings use separate calls so the headline sample has no interior clocks.
                for _ in 0..samples {
                    STAMPS.set(Some(Stamps::default()));
                    let start = Instant::now();
                    let actual = invoke(call);
                    let end = Instant::now();
                    let stamps = STAMPS.take().expect("profiling active");
                    check(actual?)?;
                    let marshalled = stamps
                        .input_ready
                        .context("adapter omitted the input timestamp")?;
                    let returned = stamps
                        .output_ready
                        .context("adapter omitted the result timestamp")?;
                    ensure!(
                        start <= marshalled && marshalled <= returned && returned <= end,
                        "adapter marked phases out of order"
                    );
                    input.push((marshalled - start).as_secs_f64() * 1e9);
                    guest.push((returned - marshalled).as_secs_f64() * 1e9);
                    output.push((end - returned).as_secs_f64() * 1e9);
                }
                Ok(Profile {
                    script,
                    rows,
                    end_to_end_ns: Distribution::new(total),
                    input_ns: Distribution::new(input),
                    script_ns: Distribution::new(guest),
                    output_ns: Distribution::new(output),
                })
            })
            .with_context(|| format!("{script} ({rows} rows)"))?;
            profiles.push(profile);
        }
    }
    Ok(profiles)
}
