use anyhow::{Result, anyhow, ensure};
use script_bench::{
    Engine, Items, ScriptCall, host_audit, host_authorize, host_step, integer_result,
};
use steel::{
    rvals::SteelVal,
    steel_vm::{engine::Engine as Steel, register_fn::RegisterFn},
};

struct SchemeEngine;

impl Engine for SchemeEngine {
    const ID: &'static str = "steel";
    const NAME: &'static str = "Scheme";
    const RUNTIME: &'static str = "Steel 0.8.3";
    const ENTRY: &'static str = "Define a top-level procedure (define (run n items) ...). The host passes items as a Scheme list of integers. Use the standard prelude.";
    const CALLBACK: &'static str = "(host-step item index)";

    fn workload(name: &str) -> &'static str {
        match name {
            "dispatch" => include_str!("../../../workloads/scheme/dispatch.scm"),
            "arithmetic" => include_str!("../../../workloads/scheme/arithmetic.scm"),
            "histogram" => include_str!("../../../workloads/scheme/histogram.scm"),
            "host-calls" => include_str!("../../../workloads/scheme/host-calls.scm"),
            _ => unreachable!("unknown workload"),
        }
    }

    fn with_script<T>(
        source: &str,
        events: bool,
        run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T> {
        let mut steel = Steel::new();
        steel.register_fn("host-step", host_step);
        if events {
            steel.register_fn("host-authorize", host_authorize);
            steel.register_fn("host-audit", host_audit);
        }
        steel
            .run(source.to_owned())
            .map_err(|error| anyhow!("{error}"))?;
        let entry = steel
            .extract_value("run")
            .map_err(|error| anyhow!("{error}"))?;
        ensure!(entry.is_function(), "run must be a procedure");
        run(&mut |input| {
            let list = |items: &[i32]| {
                SteelVal::ListV(items.iter().copied().map(SteelVal::from).collect())
            };
            let items = match &input.items {
                Items::Integers(items) => list(items),
                Items::Events(events) => {
                    SteelVal::ListV(events.iter().map(|event| list(event)).collect())
                }
            };
            let value = steel
                .call_function_with_args_from_mut_slice(entry.clone(), &mut [input.n.into(), items])
                .map_err(|error| anyhow!("{error}"))?;
            match value {
                SteelVal::IntV(value) => Ok(i32::try_from(value)?),
                SteelVal::NumV(value) => integer_result(value),
                _ => Err(anyhow!("expected a 32-bit integer, got {value}")),
            }
        })
    }
}

fn main() -> Result<()> {
    script_bench::run::<SchemeEngine>()
}
