use anyhow::{Context as _, Result, anyhow};
use rune::{
    Context, Diagnostics, Hash, Module, Source, Sources, Value, Vm, runtime::Vec, termcolor::Buffer,
};
use script_bench::{
    Engine, HostApi, Items, Output, ScriptCall, host_audit, host_authorize, host_command,
    host_lookup, host_step,
};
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
    const METER: Option<&'static str> = Some("Rune instruction budget (8000 instructions)");
    const ENTRY: &'static str = "Export a top-level pub fn run(n, items) { ... }. The host passes items as a 0-based Rune vector of integers.";
    const CALLBACK: &'static str = "host_step(item, index)";

    script_bench::workloads!("rune", "rn");

    fn with_script<T>(
        source: &str,
        api: HostApi,
        run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T> {
        let mut context = Context::with_default_modules()?;
        let mut host = Module::new();
        host.function("host_step", host_step).build()?;
        if api.has_ledger() {
            host.function("host_authorize", host_authorize).build()?;
            host.function("host_audit", host_audit).build()?;
        }
        if api == HostApi::Gameplay {
            host.function("host_lookup", host_lookup).build()?;
            host.function("host_command", host_command).build()?;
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
                Items::Bytes { .. } => anyhow::bail!("no byte-buffer binding"),
                Items::Integers(items) => integers(items)?,
                Items::Events(events) => {
                    let mut values = Vec::with_capacity(events.len())?;
                    for event in events {
                        values.push(rune::to_value(integers(event)?)?)?;
                    }
                    values
                }
                Items::FloatRows(rows) => {
                    let mut values = Vec::with_capacity(rows.len())?;
                    for row in rows {
                        let mut record = Vec::with_capacity(row.len())?;
                        for &field in row {
                            record.push(Value::from(field))?;
                        }
                        values.push(rune::to_value(record)?)?;
                    }
                    values
                }
                Items::TextRows(rows) => {
                    let mut values = Vec::with_capacity(rows.len())?;
                    for row in rows {
                        let mut record = Vec::with_capacity(row.len())?;
                        for field in row {
                            record.push(rune::to_value(field.as_str())?)?;
                        }
                        values.push(rune::to_value(record)?)?;
                    }
                    values
                }
            };
            if matches!(input.items, Items::TextRows(_)) {
                script_bench::input_ready();
            }
            let args = (i64::from(input.n), items);
            let value = if api == HostApi::MeteredLedger {
                rune::runtime::budget::with(8000, || vm.call(entry, args)).call()?
            } else {
                vm.call(entry, args)?
            };
            match input.items {
                Items::TextRows(_) => {
                    script_bench::output_ready();
                    read_rows(value, |field| Ok(field.borrow_string_ref()?.to_string()))
                        .map(Output::TextRows)
                }
                Items::FloatRows(_) => script_bench::vector_output(read_rows(value, |field| {
                    Ok(rune::from_value::<f64>(field.clone())?)
                })?),
                _ => {
                    let value: i64 = rune::from_value(value)?;
                    Ok(Output::Integer(
                        i32::try_from(value).context("expected a 32-bit integer")?,
                    ))
                }
            }
        })
    }
}

fn main() -> Result<()> {
    script_bench::run::<RuneEngine>()
}

fn read_rows<T>(
    value: Value,
    field: impl Fn(&Value) -> Result<T>,
) -> Result<std::vec::Vec<std::vec::Vec<T>>> {
    let rows: Vec = rune::from_value(value)?;
    rows.iter()
        .map(|row| row.borrow_ref::<Vec>()?.iter().map(&field).collect())
        .collect()
}
