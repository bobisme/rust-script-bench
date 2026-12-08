use anyhow::{Context as _, Result, anyhow};
use rquickjs::{Array, CatchResultExt, Context, Exception, Function, Runtime, Value};
use script_bench::{
    Engine, HostApi, Items, Output, ScriptCall, host_audit, host_authorize, host_command,
    host_lookup, host_step, integer_result,
};

use std::{cell::Cell, rc::Rc};

struct QuickJsEngine;

fn read_integer(value: &Value<'_>) -> Result<i32> {
    let number = value.as_number().context("expected a JavaScript number")?;
    integer_result(number)
}

impl Engine for QuickJsEngine {
    const ID: &'static str = "quickjs";
    const NAME: &'static str = "JavaScript";
    const RUNTIME: &'static str = "QuickJS (rquickjs 0.15.0)";
    const METER: Option<&'static str> = Some("QuickJS interrupt handler (4 runtime checks)");
    const ENTRY: &'static str = "Define a global JavaScript function named run(n, items). The host passes items as a 0-based Array of numbers. Use integer-valued Number values.";
    const NATIVE_SUSPEND: Option<&'static str> =
        Some(include_str!("../../../workloads/quickjs/suspend-native.js"));
    const NATIVE_STREAM: Option<&'static str> = Some(include_str!(
        "../../../workloads/quickjs/stream-alerts-native.js"
    ));
    const CALLBACK: &'static str = "host_step(item, index)";

    script_bench::workloads!("quickjs", "js");

    fn with_script<T>(
        source: &str,
        host: HostApi,
        run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T> {
        let runtime = Runtime::new()?;
        let meter = if host == HostApi::MeteredLedger {
            let remaining = Rc::new(Cell::new(4u32));
            let counter = remaining.clone();
            runtime.set_interrupt_handler(Some(Box::new(move || {
                let next = counter.get().saturating_sub(1);
                counter.set(next);
                next == 0
            })));
            Some(remaining)
        } else {
            None
        };
        let context = Context::full(&runtime)?;
        context.with(|ctx| {
            let globals = ctx.globals();
            let register = |name, callback: fn(i32, i32) -> i32| -> Result<()> {
                let function =
                    Function::new(ctx.clone(), move |value: Value<'_>, index: Value<'_>| {
                        let integer = |value: &Value<'_>| {
                            read_integer(value).map_err(|error| {
                                Exception::throw_type(value.ctx(), &error.to_string())
                            })
                        };
                        Ok::<_, rquickjs::Error>(callback(integer(&value)?, integer(&index)?))
                    })?;
                globals
                    .set(name, function)
                    .catch(&ctx)
                    .map_err(|error| anyhow!("{error}"))
            };
            register("host_step", host_step)?;
            if host.has_ledger() {
                register("host_authorize", host_authorize)?;
                register("host_audit", host_audit)?;
            }
            if host == HostApi::Gameplay {
                register("host_lookup", host_lookup)?;
                register("host_command", host_command)?;
            }
            ctx.eval::<(), _>(source)
                .catch(&ctx)
                .map_err(|error| anyhow!("{error}"))?;
            let entry: Function = globals
                .get("run")
                .catch(&ctx)
                .map_err(|error| anyhow!("{error}"))?;
            run(&mut |input| {
                let result = (|| {
                    let items = Array::new(ctx.clone())?;
                    match &input.items {
                        Items::Integers(values) => {
                            for (index, &item) in values.iter().enumerate() {
                                items.set(index, item)?;
                            }
                        }
                        Items::Events(events) => {
                            for (index, event) in events.iter().enumerate() {
                                let record = Array::new(ctx.clone())?;
                                for (field, &value) in event.iter().enumerate() {
                                    record.set(field, value)?;
                                }
                                items.set(index, record)?;
                            }
                        }
                        Items::FloatRows(rows) => {
                            for (index, row) in rows.iter().enumerate() {
                                let record = Array::new(ctx.clone())?;
                                for (field, &value) in row.iter().enumerate() {
                                    record.set(field, value)?;
                                }
                                items.set(index, record)?;
                            }
                        }
                        Items::TextRows(rows) => {
                            for (index, row) in rows.iter().enumerate() {
                                let record = Array::new(ctx.clone())?;
                                for (field, value) in row.iter().enumerate() {
                                    record.set(field, value.as_str())?;
                                }
                                items.set(index, record)?;
                            }
                        }
                        Items::Bytes { .. } => {
                            return Err(Exception::throw_type(&ctx, "no byte-buffer binding"));
                        }
                    }
                    if let Some(meter) = &meter {
                        meter.set(4);
                    }
                    if matches!(input.items, Items::TextRows(_)) {
                        script_bench::input_ready();
                    }
                    entry.call::<_, Value>((input.n, items))
                })();
                let value = result.catch(&ctx).map_err(|error| anyhow!("{error}"))?;
                match input.items {
                    Items::TextRows(_) => {
                        script_bench::output_ready();
                        read_rows(value).map(Output::TextRows)
                    }
                    Items::FloatRows(_) => {
                        let rows = value
                            .into_array()
                            .context("expected vector array")?
                            .iter::<Array>()
                            .map(|row| row?.iter::<f64>().collect())
                            .collect::<rquickjs::Result<_>>()?;
                        script_bench::vector_output(rows)
                    }
                    _ => read_integer(&value).map(Output::Integer),
                }
            })
        })
    }
}

fn main() -> Result<()> {
    script_bench::run::<QuickJsEngine>()
}

fn read_rows(value: Value<'_>) -> Result<Vec<Vec<String>>> {
    value
        .into_array()
        .context("expected an array of text rows")?
        .iter::<Array>()
        .map(|row| {
            row?.iter::<rquickjs::String>()
                .map(|field| Ok(field?.to_string()?))
                .collect()
        })
        .collect()
}
