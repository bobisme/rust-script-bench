use crate::{Engine, HostAction, perf::Distribution, trace_calls};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::{collections::BTreeMap, hint::black_box, time::Instant};

pub type PackageFiles = BTreeMap<String, String>;

pub trait LoadedPackage {
    fn call(&mut self, module: &str, input: i32) -> Result<i32>;

    fn prepared_worker(&self, module: &str, input: i32) -> Result<i32>;

    fn edit(&mut self, module: &str, source: &str, invalidate: &[String]) -> Result<()>;
}

const SIZE: usize = 32;
const REPLACEMENT: i32 = 121;
const ROOT: &str = "m31";

#[derive(Clone, Copy)]
enum Syntax {
    Lua,
    Starlark,
}

fn syntax<E: Engine>() -> Result<Syntax> {
    match E::NAME {
        "Lua" => Ok(Syntax::Lua),
        "Starlark" => Ok(Syntax::Starlark),
        _ => bail!("{} has no package fixture for its native loader", E::ID),
    }
}

fn name(id: usize) -> String {
    format!("m{id:02}")
}

fn dependencies(id: usize) -> Vec<usize> {
    match id {
        0..=3 => Vec::new(),
        31 => vec![30, 29, 0, 1],
        _ => vec![id - 2, (id - 4) % 4],
    }
}

fn module(syntax: Syntax, id: usize, base: i32) -> String {
    let deps = dependencies(id);
    let mut text = String::new();
    let mut sum = base.to_string();
    use std::fmt::Write;
    for (index, dep) in deps.into_iter().enumerate() {
        let module = name(dep);
        match syntax {
            Syntax::Lua => {
                writeln!(text, "local d{index} = require(\"{module}\").value").unwrap();
            }
            Syntax::Starlark => {
                writeln!(text, "load(\"{module}\", d{index} = \"value\")").unwrap();
            }
        }
        write!(sum, " + d{index}").unwrap();
    }
    writeln!(text, "host_step({id}, 0)").unwrap();
    match syntax {
        Syntax::Lua => writeln!(text, "local value = {sum}\nreturn {{ value = value, run = function(n) return n * 3 + value end }}").unwrap(),
        Syntax::Starlark => writeln!(text, "value = {sum}\ndef run(n):\n    return n * 3 + value").unwrap(),
    }
    text
}

fn oracle(modified: bool) -> (i32, Vec<String>) {
    let mut values = [0; SIZE];
    let mut changed = [false; SIZE];
    for id in 0..SIZE {
        let deps = dependencies(id);
        values[id] = if id == 0 && modified {
            REPLACEMENT
        } else {
            id as i32 + 1
        };
        values[id] += deps.iter().map(|&dep| values[dep]).sum::<i32>();
        changed[id] = id == 0 || deps.iter().any(|&dep| changed[dep]);
    }
    let affected = changed
        .iter()
        .enumerate()
        .filter(|(_, marked)| **marked)
        .map(|(id, _)| name(id))
        .collect();
    (values[SIZE - 1], affected)
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum Report {
    Unsupported {
        reason: &'static str,
    },
    Measured {
        modules: usize,
        edited_modules: usize,
        cold_ns: Distribution,
        warm_ns: Distribution,
        prepared_worker_ns: Distribution,
        edit_ns: Distribution,
    },
}

impl Report {
    pub(crate) fn print(&self) {
        match self {
            Self::Unsupported { reason } => println!("module-package: {reason}"),
            Self::Measured {
                modules,
                edited_modules,
                cold_ns,
                warm_ns,
                prepared_worker_ns,
                edit_ns,
            } => {
                println!(
                    "module-package ({modules} modules, {edited_modules} invalidated): {:.0} ns cold, {:.0} ns warm, {:.0} ns prepared worker, {:.0} ns edit (p50)",
                    cold_ns.p50, warm_ns.p50, prepared_worker_ns.p50, edit_ns.p50
                );
            }
        }
    }
}

type PackageTiming<T> = (T, Vec<(HostAction, i32, i32)>, f64);

fn timed<T>(run: impl FnOnce() -> Result<T>) -> Result<PackageTiming<T>> {
    let start = Instant::now();
    let (result, calls) = trace_calls(SIZE + 1, run);
    let elapsed = start.elapsed().as_secs_f64() * 1e9;
    Ok((result?, calls, elapsed))
}

fn check(
    value: i32,
    expected: i32,
    mut calls: Vec<(HostAction, i32, i32)>,
    ids: &[i32],
) -> Result<()> {
    calls.sort_unstable_by_key(|(_, id, _)| *id);
    ensure!(
        value == expected,
        "package returned {value}, expected {expected}"
    );
    ensure!(
        calls
            .iter()
            .map(|&(action, id, flag)| (action == HostAction::Step && flag == 0).then_some(id))
            .eq(ids.iter().copied().map(Some)),
        "package initialization trace differs: {calls:?}"
    );
    Ok(())
}

pub(crate) fn measure<E: Engine>(samples: u32, warmups: u32) -> Result<Report> {
    if !E::HAS_PACKAGES {
        return Ok(Report::Unsupported {
            reason: "adapter has no in-memory package loader",
        });
    }
    let syntax = syntax::<E>()?;
    let files = (0..SIZE)
        .map(|id| (name(id), module(syntax, id, id as i32 + 1)))
        .collect();
    let update = module(syntax, 0, REPLACEMENT);
    let (expected, _) = oracle(false);
    let (updated, invalidate) = oracle(true);
    let edited: Vec<_> = (0..SIZE)
        .filter(|&id| invalidate.contains(&name(id)))
        .map(|id| id as i32)
        .collect();
    let all: Vec<_> = (0..SIZE as i32).collect();
    let prepared = if E::PREPARED_REINITIALIZES {
        all.as_slice()
    } else {
        &[]
    };
    let mut cold_ns = Vec::new();
    let mut warm_ns = Vec::new();
    let mut prepared_worker_ns = Vec::new();
    let mut edit_ns = Vec::new();
    for _ in 0..warmups {
        let mut package = E::load_package(&files)?;
        ensure!(
            package.call(ROOT, 0)? == expected,
            "package warmup differs from oracle"
        );
    }
    for i in 0..samples {
        let input = black_box(i as i32 + 7);
        let expected = expected + 3 * input;
        let ((mut package, value), calls, ns) = timed(|| {
            let mut package = E::load_package(&files)?;
            let value = package.call(ROOT, input)?;
            Ok((package, value))
        })
        .context("load package from source")?;
        check(value, expected, calls, &all)?;
        cold_ns.push(ns);

        let (value, calls, ns) =
            timed(|| package.call(ROOT, input)).context("warm package call")?;
        check(value, expected, calls, &[])?;
        warm_ns.push(ns);

        let (value, calls, ns) =
            timed(|| package.prepared_worker(ROOT, input)).context("launch prepared worker")?;
        check(value, expected, calls, prepared)?;
        prepared_worker_ns.push(ns);

        let (value, calls, ns) = timed(|| {
            package.edit("m00", &update, &invalidate)?;
            package.call(ROOT, input)
        })
        .context("reload after dependency edit")?;
        check(value, updated + 3 * input, calls, &edited)?;
        edit_ns.push(ns);
    }
    Ok(Report::Measured {
        modules: SIZE,
        edited_modules: edited.len(),
        cold_ns: Distribution::new(cold_ns),
        warm_ns: Distribution::new(warm_ns),
        prepared_worker_ns: Distribution::new(prepared_worker_ns),
        edit_ns: Distribution::new(edit_ns),
    })
}

const PROVIDER: &str = "00-provider";
const BULK: &str = "01-bulk";
const EXPRESS: &str = "02-express";
const ENTRY: &str = "03-main";

fn provider(syntax: Syntax) -> String {
    let body = "    host_step(mass, zone * 2 + priority)\n    return mass * 7 + zone * 3 + priority * 11\n";
    match syntax {
        Syntax::Lua => format!(
            "local function cost(zone, mass, priority)\n{body}end\nreturn {{cost = cost}}\n"
        ),
        Syntax::Starlark => format!("def cost(zone, mass, priority):\n{body}"),
    }
}

fn consumer(syntax: Syntax) -> String {
    let call = "cost(mass, zone)";
    match syntax {
        Syntax::Lua => format!(
            "local cost = require(\"{PROVIDER}\").cost\nlocal function run(n)\n    local mass = math.floor(n / 100)\n    local zone = math.floor(n / 10) % 10\n    return {call}\nend\nreturn {{run = run}}\n"
        ),
        Syntax::Starlark => format!(
            "load(\"{PROVIDER}\", \"cost\")\ndef run(n):\n    mass = n // 100\n    zone = (n // 10) % 10\n    return {call}\n"
        ),
    }
}

fn migration_sources<E: Engine>() -> Result<PackageFiles> {
    let syntax = syntax::<E>()?;
    let entry = match syntax {
        Syntax::Lua => format!(
            "local bulk = require(\"{BULK}\").run\nlocal express = require(\"{EXPRESS}\").run\nreturn {{run = function(n) return bulk(n) * 2 + express(n) end}}\n"
        ),
        Syntax::Starlark => format!(
            "load(\"{BULK}\", bulk = \"run\")\nload(\"{EXPRESS}\", express = \"run\")\ndef run(n):\n    return bulk(n) * 2 + express(n)\n"
        ),
    };
    Ok([
        (BULK.into(), consumer(syntax)),
        (EXPRESS.into(), consumer(syntax)),
        (ENTRY.into(), entry),
    ]
    .into_iter()
    .collect())
}

pub(crate) fn migration_cases(public: bool) -> Vec<i32> {
    if public {
        vec![0, 101, 170, 8091]
    } else {
        let mut cases = vec![1, 9991, 9900];
        cases.extend((0..24).map(|i| 100 * ((i * 23 + 7) % 100) + 10 * ((i * 7 + 3) % 10) + i % 2));
        cases
    }
}

pub(crate) fn migration_prompt<E: Engine>() -> Result<()> {
    let starter = migration_sources::<E>()?;
    println!("Migrate a {} freight-pricing package to the v2 provider. The host owns 00-provider and substitutes its v2 source at grading time.

The old provider exposed cost(mass, zone). The v2 provider exposes cost(zone, mass, priority), with priority 0 for standard or 1 for express. Both report prices in cents. Standard prices remain 7 * mass + 3 * zone. Express adds 11 cents.
Each supplied run(n) receives mass * 100 + zone * 10 + priority. Mass is in [0, 99], zone is in [0, 9], and priority is 0 or 1.
01-bulk supplies priority 0 regardless of the request. 02-express forwards the request priority. 03-main returns twice the bulk cost plus the express cost.
The same loaded package handles multiple requests. Prices and provider calls depend only on the current request.
Keep the dependency structure. Each consumer must call the provider exactly once. The main module must call the two consumers in order, bulk first. Preserve the named run exports and use no I/O.

Return one JSON object whose only keys are 01-bulk, 02-express, and 03-main, with complete source code as string values. The starter object is below.

{}

Examples (n -> bulk, express, main)", E::NAME, serde_json::to_string_pretty(&starter)?);
    for n in migration_cases(true) {
        let (mass, zone, priority) = (n / 100, n / 10 % 10, n % 10);
        let standard = 7 * mass + 3 * zone;
        println!(
            "{n} -> {standard}, {}, {}",
            standard + 11 * priority,
            3 * standard + 11 * priority
        );
    }
    Ok(())
}

fn audit_export(syntax: Syntax, actual: &str, id: i32) -> String {
    match syntax {
        Syntax::Lua => format!(
            "local run = require(\"{actual}\").run\nreturn {{run = function(n) host_step({id}, n); return run(n) end}}\n"
        ),
        Syntax::Starlark => format!(
            "load(\"{actual}\", source_run = \"run\")\ndef run(n):\n    host_step({id}, n)\n    return source_run(n)\n"
        ),
    }
}

pub(crate) fn grade_migration<E: Engine>(submission: &str, n: i32) -> Result<()> {
    let mut files: PackageFiles = serde_json::from_str(submission).context("read package JSON")?;
    ensure!(
        files.len() == 3
            && [BULK, EXPRESS, ENTRY]
                .iter()
                .all(|key| files.contains_key(*key)),
        "expected exactly 01-bulk, 02-express, and 03-main"
    );
    let syntax = syntax::<E>()?;
    files.insert(PROVIDER.into(), provider(syntax));
    for (name, audit_id) in [(BULK, -1), (EXPRESS, -2)] {
        let actual = format!("source-{name}");
        let original = files
            .insert(name.into(), audit_export(syntax, &actual, audit_id))
            .expect("validated package keys");
        files.insert(actual, original);
    }
    let mut package = E::load_package(&files)?;
    let alternate = 100 * ((n / 100 + 17) % 100) + 10 * ((n / 10 + 3) % 10) + (1 - n % 10);
    for request in [n, alternate, n] {
        check_price(&mut *package, request)?;
    }
    Ok(())
}

fn check_price(package: &mut dyn LoadedPackage, n: i32) -> Result<()> {
    let (mass, zone, priority) = (n / 100, n / 10 % 10, n % 10);
    let standard = 7 * mass + 3 * zone;
    let basic_call = (HostAction::Step, mass, zone * 2);
    let express_call = (HostAction::Step, mass, zone * 2 + priority);
    let bulk_entry = (HostAction::Step, -1, n);
    let express_entry = (HostAction::Step, -2, n);
    for (entry, expected, trace) in [
        (BULK, standard, vec![bulk_entry, basic_call]),
        (
            EXPRESS,
            standard + 11 * priority,
            vec![express_entry, express_call],
        ),
        (
            ENTRY,
            3 * standard + 11 * priority,
            vec![bulk_entry, basic_call, express_entry, express_call],
        ),
    ] {
        let (value, calls) = trace_calls(trace.len() + 1, || package.call(entry, n));
        ensure!(
            value? == expected && calls == trace,
            "{entry} differs from its price or provider-call oracle"
        );
    }
    Ok(())
}
