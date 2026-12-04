use anyhow::{Context, Result, anyhow};
use script_bench::{Engine, Items, ScriptCall};
use starlark::{
    environment::{GlobalsBuilder, Module},
    eval::Evaluator,
    starlark_module,
    syntax::{AstModule, Dialect},
    values::list::AllocList,
};

struct StarlarkEngine;

#[starlark_module]
fn host_api(builder: &mut GlobalsBuilder) {
    fn host_step(value: i32, index: i32) -> anyhow::Result<i32> {
        Ok(script_bench::host_step(value, index))
    }
}

#[starlark_module]
fn event_api(builder: &mut GlobalsBuilder) {
    fn host_authorize(sender: i32, proposed: i32) -> anyhow::Result<i32> {
        Ok(script_bench::host_authorize(sender, proposed))
    }
    fn host_audit(index: i32, balance: i32) -> anyhow::Result<i32> {
        Ok(script_bench::host_audit(index, balance))
    }
}

impl Engine for StarlarkEngine {
    const ID: &'static str = "starlark";
    const NAME: &'static str = "Starlark";
    const RUNTIME: &'static str = "starlark-rust 0.14.3 (standard dialect)";
    const ENTRY: &'static str = "Define a top-level function def run(n, items):. The host passes items as a 0-based Starlark list of integers. Use the standard dialect.";
    const CALLBACK: &'static str = "host_step(item, index)";

    fn workload(name: &str) -> &'static str {
        match name {
            "dispatch" => include_str!("../../../workloads/starlark/dispatch.star"),
            "arithmetic" => include_str!("../../../workloads/starlark/arithmetic.star"),
            "histogram" => include_str!("../../../workloads/starlark/histogram.star"),
            "host-calls" => include_str!("../../../workloads/starlark/host-calls.star"),
            _ => unreachable!("unknown workload"),
        }
    }

    fn with_script<T>(
        source: &str,
        events: bool,
        run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T> {
        let ast = AstModule::parse("submission.star", source.to_owned(), &Dialect::Standard)
            .map_err(|error| anyhow!("{error}"))?;
        let mut globals = GlobalsBuilder::standard().with(host_api);
        if events {
            globals = globals.with(event_api);
        }
        let globals = globals.build();
        Module::with_temp_heap(|module| {
            let mut eval = Evaluator::new(&module);
            eval.eval_module(ast, &globals)
                .map_err(|error| anyhow!("{error}"))?;
            module.get("run").context("missing run function")?;
            run(&mut |input| {
                let heap = module.heap();
                let items = match &input.items {
                    Items::Integers(items) => heap.alloc(AllocList(items.iter().copied())),
                    Items::Events(events) => heap.alloc(AllocList(
                        events
                            .iter()
                            .map(|event| heap.alloc(AllocList(event.iter().copied()))),
                    )),
                };
                let args = [heap.alloc(input.n), items];
                // Re-read the rooted value after each call because GC can move it.
                let entry = module.get("run").context("missing run function")?;
                let value = eval
                    .eval_function(entry, &args, &[])
                    .map_err(|error| anyhow!("{error}"))?;
                value.unpack_i32().context("expected a 32-bit integer")
            })
        })
    }
}

fn main() -> Result<()> {
    script_bench::run::<StarlarkEngine>()
}
