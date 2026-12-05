use anyhow::{Context as _, Result, anyhow};
use rune::{
    Context, Diagnostics, Hash, Module, Source, Sources, Value, Vm, runtime::Vec, termcolor::Buffer,
};
use script_bench::{Engine, Items, ScriptCall, host_audit, host_authorize, host_step};
use std::sync::Arc;

struct RuneEngine;

fn integers(items: &[i32]) -> Result<Vec> {
    let mut values = Vec::with_capacity(items.len())?;
    for &item in items {
        values.push(Value::from(i64::from(item)))?;
    }
    Ok(values)
}

impl Engine for RuneEngine {
    const ID: &'static str = "rune";
    const NAME: &'static str = "Rune";
    const RUNTIME: &'static str = "Rune 0.14.2";
    const ENTRY: &'static str = "Export a top-level pub fn run(n, items) { ... }. The host passes items as a 0-based Rune vector of integers.";
    const CALLBACK: &'static str = "host_step(item, index)";

    fn workload(name: &str) -> &'static str {
        match name {
            "dispatch" => include_str!("../../../workloads/rune/dispatch.rn"),
            "arithmetic" => include_str!("../../../workloads/rune/arithmetic.rn"),
            "histogram" => include_str!("../../../workloads/rune/histogram.rn"),
            "host-calls" => include_str!("../../../workloads/rune/host-calls.rn"),
            _ => unreachable!("unknown workload"),
        }
    }

    fn with_script<T>(
        source: &str,
        events: bool,
        run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T> {
        let mut context = Context::with_default_modules()?;
        let mut host = Module::new();
        host.function("host_step", host_step).build()?;
        if events {
            host.function("host_authorize", host_authorize).build()?;
            host.function("host_audit", host_audit).build()?;
        }
        context.install(host)?;

        let mut sources = Sources::new();
        sources.insert(Source::new("submission.rn", source)?)?;
        let mut diagnostics = Diagnostics::new();
        let unit = rune::prepare(&mut sources)
            .with_context(&context)
            .with_diagnostics(&mut diagnostics)
            .build()
            .map_err(|error| {
                let mut buffer = Buffer::no_color();
                if diagnostics.emit(&mut buffer, &sources).is_ok() && !buffer.as_slice().is_empty()
                {
                    anyhow!("{}", String::from_utf8_lossy(buffer.as_slice()).trim_end())
                } else {
                    anyhow!(error)
                }
            })?;
        let mut vm = Vm::new(Arc::new(context.runtime()?), Arc::new(unit));
        let entry = Hash::type_hash(["run"]);
        vm.lookup_function(entry).context("missing run function")?;
        run(&mut |input| {
            let items = match &input.items {
                Items::Integers(items) => integers(items)?,
                Items::Events(events) => {
                    let mut values = Vec::with_capacity(events.len())?;
                    for event in events {
                        values.push(rune::to_value(integers(event)?)?)?;
                    }
                    values
                }
            };
            let value = vm.call(entry, (i64::from(input.n), items))?;
            let value: i64 = rune::from_value(value)?;
            i32::try_from(value).context("expected a 32-bit integer")
        })
    }
}

fn main() -> Result<()> {
    script_bench::run::<RuneEngine>()
}
