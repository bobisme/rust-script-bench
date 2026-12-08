use anyhow::{Result, anyhow, ensure};
use rhai::{
    Array, CallFnOptions, Dynamic, Engine as Rhai, EvalAltResult, INT, ImmutableString, Scope,
};
use script_bench::{
    Engine, HostApi, Items, Output, ScriptCall, host_audit, host_authorize, host_command,
    host_lookup, host_step,
};

struct RhaiEngine;

fn register(engine: &mut Rhai, name: &str, callback: fn(i32, i32) -> i32) {
    engine.register_fn(
        name,
        move |left: INT, right: INT| -> std::result::Result<INT, Box<EvalAltResult>> {
            let integer = |value| {
                i32::try_from(value).map_err(|_| "callback argument is outside the 32-bit range")
            };
            Ok(INT::from(callback(integer(left)?, integer(right)?)))
        },
    );
}

impl Engine for RhaiEngine {
    const ID: &'static str = "rhai";
    const NAME: &'static str = "Rhai";
    const RUNTIME: &'static str = "Rhai 1.27.0";
    const METER: Option<&'static str> = Some("Rhai operation count (4500 operations)");
    const ENTRY: &'static str = "Define a top-level Rhai function fn run(n, items) { ... }. The host passes items as a 0-based Rhai array of integers.";
    const CALLBACK: &'static str = "host_step(item, index)";

    script_bench::workloads!("rhai", "rhai");

    fn with_script<T>(
        source: &str,
        host: HostApi,
        run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T> {
        let mut engine = Rhai::new();
        register(&mut engine, "host_step", host_step);
        if host.has_ledger() {
            register(&mut engine, "host_authorize", host_authorize);
            register(&mut engine, "host_audit", host_audit);
        }
        if host == HostApi::Gameplay {
            register(&mut engine, "host_lookup", host_lookup);
            register(&mut engine, "host_command", host_command);
        }
        if host == HostApi::MeteredLedger {
            engine.set_max_operations(4500);
        }
        let ast = engine.compile(source).map_err(|error| anyhow!("{error}"))?;
        ensure!(
            ast.iter_functions()
                .any(|function| function.name == "run" && function.params.len() == 2),
            "missing run(n, items) function"
        );
        let mut scope = Scope::new();
        engine
            .run_ast_with_scope(&mut scope, &ast)
            .map_err(|error| anyhow!("{error}"))?;
        run(&mut |input| {
            let integer = |&value| Dynamic::from_int(INT::from(value));
            let items: Array = match &input.items {
                Items::Bytes { .. } => anyhow::bail!("no byte-buffer binding"),
                Items::Integers(items) => items.iter().map(integer).collect(),
                Items::Events(events) => events
                    .iter()
                    .map(|event| Dynamic::from_array(event.iter().map(integer).collect()))
                    .collect(),
                Items::FloatRows(rows) => rows
                    .iter()
                    .map(|row| {
                        Dynamic::from_array(row.iter().copied().map(Dynamic::from_float).collect())
                    })
                    .collect(),
                Items::TextRows(rows) => rows
                    .iter()
                    .map(|row| {
                        Dynamic::from_array(
                            row.iter()
                                .map(|value| Dynamic::from(value.clone()))
                                .collect(),
                        )
                    })
                    .collect(),
            };
            if matches!(input.items, Items::TextRows(_)) {
                script_bench::input_ready();
            }
            let value: Dynamic = engine
                .call_fn_with_options(
                    CallFnOptions::new().eval_ast(false),
                    &mut scope,
                    &ast,
                    "run",
                    (INT::from(input.n), items),
                )
                .map_err(|error| anyhow!("{error}"))?;
            match input.items {
                Items::TextRows(_) => {
                    script_bench::output_ready();
                    read_rows(value, |field| {
                        field
                            .try_cast::<ImmutableString>()
                            .map(|text| text.to_string())
                            .ok_or_else(|| anyhow!("expected a string field"))
                    })
                    .map(Output::TextRows)
                }
                Items::FloatRows(_) => script_bench::vector_output(read_rows(value, |field| {
                    field
                        .as_float()
                        .map_err(|kind| anyhow!("expected a float, got {kind}"))
                })?),
                _ => {
                    let value = value
                        .as_int()
                        .map_err(|kind| anyhow!("expected an integer, got {kind}"))?;
                    Ok(Output::Integer(i32::try_from(value)?))
                }
            }
        })
    }
}

fn main() -> Result<()> {
    script_bench::run::<RhaiEngine>()
}

fn read_rows<T>(value: Dynamic, field: impl Fn(Dynamic) -> Result<T>) -> Result<Vec<Vec<T>>> {
    let array = |value: Dynamic| {
        value
            .try_cast::<Array>()
            .ok_or_else(|| anyhow!("expected an array"))
    };
    array(value)?
        .into_iter()
        .map(|row| array(row)?.into_iter().map(&field).collect())
        .collect()
}
