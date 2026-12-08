use anyhow::{Context, Result, anyhow};
use script_bench::{
    Engine, HostApi, Input, Items, LoadedPackage, Output, PackageFiles, ScriptCall,
};
use starlark::{
    environment::{FrozenModule, Globals, GlobalsBuilder, Module},
    eval::{Evaluator, ReturnFileLoader},
    starlark_module,
    syntax::{AstModule, Dialect},
    values::{
        UnpackValue, Value,
        float::StarlarkFloat,
        list::{AllocList, ListRef},
    },
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

struct StarlarkEngine;

#[starlark_module]
fn gameplay_api(builder: &mut GlobalsBuilder) {
    fn host_lookup(worker: i32, field: i32) -> anyhow::Result<i32> {
        Ok(script_bench::host_lookup(worker, field))
    }

    fn host_command(worker: i32, command: i32) -> anyhow::Result<i32> {
        Ok(script_bench::host_command(worker, command))
    }
}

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
    const METER: Option<&'static str> = Some("Starlark evaluator tick limit (128 ticks)");
    const ENTRY: &'static str = "Define a top-level function def run(n, items):. The host passes items as a 0-based Starlark list of integers. Use the standard dialect.";
    const FRESH_HEAP: bool = true;
    const HAS_PACKAGES: bool = true;
    const CALLBACK: &'static str = "host_step(item, index)";

    script_bench::workloads!("starlark", "star");

    fn with_script<T>(
        source: &str,
        host: HostApi,
        run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T> {
        let ast = parse("submission.star", source)?;
        let globals = globals(host);
        Module::with_temp_heap(|module| {
            let mut eval = Evaluator::new(&module);
            eval.eval_module(ast, &globals)
                .map_err(|error| anyhow!("{error}"))?;
            module.get("run").context("missing run function")?;
            run(&mut |input| {
                // The module roots the entry through evaluation and collection.
                let entry = module.get("run").context("missing run function")?;
                let mut limited;
                let active = if host == HostApi::MeteredLedger {
                    // The tick counter is tied to an evaluator. Keep the loaded module
                    // and entry rooted while setting a new budget for each evaluation.
                    limited = Evaluator::new(&module);
                    limited.set_max_tick_count(128)?;
                    &mut limited
                } else {
                    &mut eval
                };
                invoke(&module, active, entry, input)
            })
        })
    }

    fn with_fresh_script<T>(
        source: &str,
        host: HostApi,
        run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T> {
        let globals = globals(host);
        let ast = parse("submission.star", source)?;
        let frozen = evaluate_frozen(ast, &globals, &BTreeMap::new())?;
        let entry = frozen.get("run").map_err(|error| anyhow!("{error}"))?;
        run(&mut |input| {
            let mut retire = None;
            let result = Module::with_temp_heap(|module| {
                let value = module.heap().access_owned_frozen_value(&entry);
                let result = invoke(&module, &mut Evaluator::new(&module), value, input);
                retire = Some(Instant::now());
                result
            });
            script_bench::record_recycle(retire.expect("evaluation scope returned").elapsed());
            result
        })
    }

    fn load_package(files: &PackageFiles) -> Result<Box<dyn LoadedPackage>> {
        Ok(Box::new(StarlarkPackage {
            sources: files.clone(),
            globals: globals(HostApi::Basic),
            loaded: BTreeMap::new(),
        }))
    }
}

fn invoke<'v>(
    module: &Module<'v>,
    eval: &mut Evaluator<'v, '_, '_>,
    entry: Value<'v>,
    input: &Input,
) -> Result<Output> {
    let heap = module.heap();
    let items = match &input.items {
        Items::Bytes { .. } => anyhow::bail!("no byte-buffer binding"),
        Items::Integers(items) => heap.alloc(AllocList(items.iter().copied())),
        Items::Events(events) => heap.alloc(AllocList(
            events
                .iter()
                .map(|event| heap.alloc(AllocList(event.iter().copied()))),
        )),
        Items::FloatRows(rows) => heap
            .alloc(AllocList(rows.iter().map(|row| {
                heap.alloc(AllocList(row.iter().copied().map(StarlarkFloat)))
            }))),
        Items::TextRows(rows) => heap
            .alloc(AllocList(rows.iter().map(|row| {
                heap.alloc(AllocList(row.iter().map(String::as_str)))
            }))),
    };
    let args = [heap.alloc(input.n), items];
    if matches!(input.items, Items::TextRows(_)) {
        script_bench::input_ready();
    }
    let value = eval
        .eval_function(entry, &args, &[])
        .map_err(|error| anyhow!("{error}"))?;
    match input.items {
        Items::TextRows(_) => {
            script_bench::output_ready();
            read_rows(value, |field| {
                field
                    .unpack_str()
                    .map(str::to_owned)
                    .context("expected a string field")
            })
            .map(Output::TextRows)
        }
        Items::FloatRows(_) => script_bench::vector_output(read_rows(value, |field| {
            StarlarkFloat::unpack_value(field)
                .map_err(|error| anyhow!("{error}"))?
                .map(|number| number.0)
                .context("expected a float field")
        })?),
        _ => value
            .unpack_i32()
            .map(Output::Integer)
            .context("expected a 32-bit integer"),
    }
}

fn parse(name: &str, source: &str) -> Result<AstModule> {
    AstModule::parse(name, source.to_owned(), &Dialect::Standard)
        .map_err(|error| anyhow!("{error}"))
}

fn globals(host: HostApi) -> Globals {
    let mut globals = GlobalsBuilder::standard().with(host_api);
    if host.has_ledger() {
        globals = globals.with(event_api);
    }
    if host == HostApi::Gameplay {
        globals = globals.with(gameplay_api);
    }
    globals.build()
}

fn evaluate_frozen(
    ast: AstModule,
    globals: &Globals,
    loaded: &BTreeMap<String, FrozenModule>,
) -> Result<FrozenModule> {
    let modules = loaded
        .iter()
        .map(|(name, module)| (name.as_str(), module))
        .collect();
    let loader = ReturnFileLoader { modules: &modules };
    Module::with_temp_heap(|module| {
        {
            let mut eval = Evaluator::new(&module);
            eval.set_loader(&loader);
            eval.eval_module(ast, globals)
                .map_err(|error| anyhow!("{error}"))?;
        }
        module.freeze().map_err(|error| anyhow!("{error:?}"))
    })
}

struct StarlarkPackage {
    sources: PackageFiles,
    globals: Globals,
    loaded: BTreeMap<String, FrozenModule>,
}

impl StarlarkPackage {
    fn load(&mut self, name: &str, visiting: &mut BTreeSet<String>) -> Result<()> {
        if self.loaded.contains_key(name) {
            return Ok(());
        }
        anyhow::ensure!(visiting.insert(name.to_owned()), "cyclic load for {name}");
        let source = self
            .sources
            .get(name)
            .with_context(|| format!("unknown module {name}"))?;
        let ast = parse(name, source)?;
        for import in ast.loads() {
            self.load(import.module_id, visiting)?;
        }
        let frozen = evaluate_frozen(ast, &self.globals, &self.loaded)?;
        self.loaded.insert(name.to_owned(), frozen);
        visiting.remove(name);
        Ok(())
    }
}

impl LoadedPackage for StarlarkPackage {
    fn call(&mut self, module: &str, input: i32) -> Result<i32> {
        self.load(module, &mut BTreeSet::new())?;
        self.prepared_worker(module, input)
    }

    fn prepared_worker(&self, module: &str, input: i32) -> Result<i32> {
        let entry = self
            .loaded
            .get(module)
            .context("module has not been prepared")?
            .get("run")
            .map_err(|error| anyhow!("{error}"))?;
        Module::with_temp_heap(|module| {
            let mut eval = Evaluator::new(&module);
            let args = [module.heap().alloc(input)];
            eval.eval_function(module.heap().access_owned_frozen_value(&entry), &args, &[])
                .map_err(|error| anyhow!("{error}"))?
                .unpack_i32()
                .context("expected a package integer")
        })
    }

    fn edit(&mut self, module: &str, source: &str, invalidate: &[String]) -> Result<()> {
        *self
            .sources
            .get_mut(module)
            .context("unknown edited module")? = source.to_owned();
        for name in invalidate {
            self.loaded.remove(name);
        }
        Ok(())
    }
}

fn main() -> Result<()> {
    script_bench::run::<StarlarkEngine>()
}

fn read_rows<'v, T>(
    value: Value<'v>,
    field: impl Fn(Value<'v>) -> Result<T>,
) -> Result<Vec<Vec<T>>> {
    ListRef::from_value(value)
        .context("expected a list of rows")?
        .iter()
        .map(|row| {
            ListRef::from_value(row)
                .context("expected a row")?
                .iter()
                .map(&field)
                .collect()
        })
        .collect()
}
