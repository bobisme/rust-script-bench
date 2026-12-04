use anyhow::{Context as _, Result, anyhow};
use rquickjs::{Array, CatchResultExt, Context, Exception, Function, Runtime, Value};
use script_bench::{
    Engine, Items, ScriptCall, host_audit, host_authorize, host_step, integer_result,
};

struct QuickJsEngine;

fn read_integer(value: &Value<'_>) -> Result<i32> {
    let number = value.as_number().context("expected a JavaScript number")?;
    integer_result(number)
}

impl Engine for QuickJsEngine {
    const ID: &'static str = "quickjs";
    const NAME: &'static str = "JavaScript";
    const RUNTIME: &'static str = "QuickJS (rquickjs 0.15.0)";
    const ENTRY: &'static str = "Define a global JavaScript function named run(n, items). The host passes items as a 0-based Array of numbers. Use integer-valued Number values.";
    const CALLBACK: &'static str = "host_step(item, index)";

    fn workload(name: &str) -> &'static str {
        match name {
            "dispatch" => include_str!("../../../workloads/quickjs/dispatch.js"),
            "arithmetic" => include_str!("../../../workloads/quickjs/arithmetic.js"),
            "histogram" => include_str!("../../../workloads/quickjs/histogram.js"),
            "host-calls" => include_str!("../../../workloads/quickjs/host-calls.js"),
            _ => unreachable!("unknown workload"),
        }
    }

    fn with_script<T>(
        source: &str,
        events: bool,
        run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T> {
        let runtime = Runtime::new()?;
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
            if events {
                register("host_authorize", host_authorize)?;
                register("host_audit", host_audit)?;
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
                    }
                    entry.call::<_, Value>((input.n, items))
                })();
                let value = result.catch(&ctx).map_err(|error| anyhow!("{error}"))?;
                read_integer(&value)
            })
        })
    }
}

fn main() -> Result<()> {
    script_bench::run::<QuickJsEngine>()
}
