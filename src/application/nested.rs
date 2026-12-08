use super::{Profile, elapsed_ns, integer};
use crate::{Engine, HostApi, Input, Items, ScriptCall, gameplay};
use anyhow::{Result, ensure};
use std::time::Instant;

fn input(n: i32, failure: i32) -> Input {
    Input {
        n,
        items: Items::Integers(vec![failure]),
    }
}

fn deferred(call: &mut ScriptCall<'_>, depth: i32, failure: i32) -> Result<i32> {
    let status = integer(call(&input(depth, failure))?)?;
    if status != 0 {
        return Ok(status);
    }
    if depth > 0 {
        let status = deferred(call, depth - 1, failure)?;
        if status != 0 {
            return Ok(status);
        }
    }
    integer(call(&input(-depth - 1, failure))?)
}

fn oracle(depth: i32, failure: i32) -> Vec<(i32, i32)> {
    let mut commands = ((failure.max(0))..=depth)
        .rev()
        .map(|level| (level, 100 + level))
        .collect::<Vec<_>>();
    if failure < 0 {
        commands.extend((0..=depth).map(|level| (level, 200 + level)));
    }
    commands
}

pub(super) fn measure<E: Engine>(samples: u32, warmups: u32) -> Result<Vec<Profile>> {
    let mut profiles = Vec::new();
    for depth in [1, 4, 12] {
        let failing_depth = depth / 2;
        let expected = oracle(depth, -1);
        let attempted = oracle(depth, failing_depth);
        for (mode, source, native) in [
            ("deferred", Some(E::workload("nested-callbacks")), false),
            ("reentrant", E::NATIVE_NESTED, true),
        ] {
            let Some(source) = source else { continue };
            let mut normal = Vec::new();
            let mut rejected = Vec::new();
            let mut recovered = Vec::new();
            E::with_script(
                source,
                if native {
                    HostApi::Reentrant
                } else {
                    HostApi::Gameplay
                },
                |call| {
                    for pass in 0..samples + warmups {
                        for (failure, want, timing) in [
                            (-1, &expected, &mut normal),
                            (failing_depth, &attempted, &mut rejected),
                            (-1, &expected, &mut recovered),
                        ] {
                            gameplay::reset_command_trace(want.len());
                            let start = Instant::now();
                            let outcome = if native {
                                integer(call(&input(depth, failure))?)?
                            } else {
                                deferred(call, depth, failure)?
                            };
                            let ns = elapsed_ns(start);
                            ensure!(
                                outcome == if failure < 0 { 0 } else { -1 },
                                "nested hook returned the wrong status"
                            );
                            gameplay::check_commands(want)?;
                            if pass >= warmups {
                                timing.push(ns);
                            }
                        }
                    }
                    Ok(())
                },
            )?;
            let mut profile = Profile::new(mode, depth as usize);
            profile.record("dispatch", normal);
            profile.record("rejected_dispatch", rejected);
            profile.record("recovery_dispatch", recovered);
            profiles.push(profile);
        }
    }
    if E::NATIVE_NESTED.is_none() {
        profiles.push(Profile::unsupported(
            "reentrant",
            "no synchronous callback-to-guest binding",
        ));
    }
    Ok(profiles)
}
