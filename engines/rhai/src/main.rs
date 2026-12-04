use anyhow::{Result, anyhow, ensure};
use rhai::{Array, CallFnOptions, Dynamic, Engine as Rhai, EvalAltResult, INT, Scope};
use script_bench::{Engine, Items, ScriptCall, host_audit, host_authorize, host_step};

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
    const ENTRY: &'static str = "Define a top-level Rhai function fn run(n, items) { ... }. The host passes items as a 0-based Rhai array of integers.";
    const CALLBACK: &'static str = "host_step(item, index)";

    fn workload(name: &str) -> &'static str {
        match name {
            "dispatch" => include_str!("../../../workloads/rhai/dispatch.rhai"),
            "arithmetic" => include_str!("../../../workloads/rhai/arithmetic.rhai"),
            "histogram" => include_str!("../../../workloads/rhai/histogram.rhai"),
            "host-calls" => include_str!("../../../workloads/rhai/host-calls.rhai"),
            _ => unreachable!("unknown workload"),
        }
    }

    fn with_script<T>(
        source: &str,
        events: bool,
        run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T> {
        let mut engine = Rhai::new();
        register(&mut engine, "host_step", host_step);
        if events {
            register(&mut engine, "host_authorize", host_authorize);
            register(&mut engine, "host_audit", host_audit);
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
                Items::Integers(items) => items.iter().map(integer).collect(),
                Items::Events(events) => events
                    .iter()
                    .map(|event| Dynamic::from_array(event.iter().map(integer).collect()))
                    .collect(),
            };
            let result: INT = engine
                .call_fn_with_options(
                    CallFnOptions::new().eval_ast(false),
                    &mut scope,
                    &ast,
                    "run",
                    (INT::from(input.n), items),
                )
                .map_err(|error| anyhow!("{error}"))?;
            Ok(i32::try_from(result)?)
        })
    }
}

fn main() -> Result<()> {
    script_bench::run::<RhaiEngine>()
}
