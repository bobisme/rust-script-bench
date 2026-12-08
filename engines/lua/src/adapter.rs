use crate::{ADAPTER_ID, RUNTIME};
use anyhow::{Context, Result, anyhow, bail};
use mlua::{
    ChunkMode, Function, HookTriggers, Lua, LuaOptions, StdLib, Table, UserData, UserDataMethods,
    Value, VmState,
};
use script_bench::{
    Engine, HostApi, Items, LoadedPackage, NativeEntityHandle, Output, PackageFiles, ScriptCall,
    host_audit, host_authorize, host_command, host_lookup, host_step, integer_result,
};
use std::{cell::Cell, collections::BTreeMap, rc::Rc, sync::Arc};

pub(crate) struct LuaEngine;

struct ReadOnlyBytes(Arc<[u8]>);

impl UserData for ReadOnlyBytes {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(mlua::MetaMethod::Len, |_, bytes, ()| Ok(bytes.0.len()));
        methods.add_method("byte", |_, bytes, index: usize| {
            Ok(index
                .checked_sub(1)
                .and_then(|index| bytes.0.get(index).copied()))
        });
    }
}

struct EntityHandle(NativeEntityHandle);

impl UserData for EntityHandle {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("update", |_, handle, ()| Ok(handle.0.update()));
    }
}

fn read_integer(value: Value) -> Result<i32> {
    match value {
        Value::Integer(value) => Ok(i32::try_from(value)?),
        Value::Number(value) => integer_result(value),
        _ => Err(anyhow!(
            "expected a 32-bit integer, got {}",
            value.type_name()
        )),
    }
}

impl Engine for LuaEngine {
    const ID: &'static str = ADAPTER_ID;
    const NAME: &'static str = "Lua";
    const RUNTIME: &'static str = RUNTIME;
    const METER: Option<&'static str> =
        Some("Lua instruction hook (8000 instructions; LuaJIT interpreter when limited)");
    const ENTRY: &'static str = "Define a global function named run(n, items). The host passes items as a dense 1-based table of integers.";
    const NATIVE_SUSPEND: Option<&'static str> =
        Some(include_str!("../../../workloads/lua/suspend-native.lua"));
    const HAS_PACKAGES: bool = true;
    const PREPARED_REINITIALIZES: bool = true;
    const NATIVE_PACKED_SOURCE: Option<&'static str> = Some(include_str!(
        "../../../workloads/lua/packed-chunk-native.lua"
    ));
    const NATIVE_STREAM: Option<&'static str> = Some(include_str!(
        "../../../workloads/lua/stream-alerts-native.lua"
    ));
    const NATIVE_HANDLES: Option<&'static str> = Some(include_str!(
        "../../../workloads/lua/handle-lifetime-native.lua"
    ));
    const NATIVE_NESTED: Option<&'static str> = Some(include_str!(
        "../../../workloads/lua/nested-callbacks-native.lua"
    ));
    const CALLBACK: &'static str = "host_step(item, index)";

    script_bench::workloads!("lua", "lua");

    fn with_script<T>(
        source: &str,
        host: HostApi,
        run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T> {
        let lua = Lua::new();
        let meter = if host == HostApi::MeteredLedger {
            if ADAPTER_ID == "luajit" {
                lua.load("jit.off()")
                    .exec()
                    .map_err(|error| anyhow!("{error}"))?;
            }
            let remaining = Rc::new(Cell::new(80u32));
            let counter = remaining.clone();
            lua.set_hook(
                HookTriggers::new().every_nth_instruction(100),
                move |_, _| {
                    let next = counter.get().saturating_sub(1);
                    counter.set(next);
                    if next == 0 {
                        return Err(mlua::Error::RuntimeError(
                            "instruction budget exceeded".into(),
                        ));
                    }
                    Ok(VmState::Continue)
                },
            )
            .map_err(|error| anyhow!("{error}"))?;
            Some(remaining)
        } else {
            None
        };
        let register = |name, callback: fn(i32, i32) -> i32| -> mlua::Result<()> {
            let function = lua.create_function(move |_, (value, index): (Value, Value)| {
                let integer = |value| {
                    read_integer(value)
                        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))
                };
                Ok(callback(integer(value)?, integer(index)?))
            })?;
            lua.globals().set(name, function)
        };
        register("host_step", host_step).map_err(|error| anyhow!("{error}"))?;
        if host.has_ledger() {
            register("host_authorize", host_authorize).map_err(|error| anyhow!("{error}"))?;
            register("host_audit", host_audit).map_err(|error| anyhow!("{error}"))?;
        }
        if host.has_gameplay() {
            register("host_lookup", host_lookup).map_err(|error| anyhow!("{error}"))?;
            register("host_command", host_command).map_err(|error| anyhow!("{error}"))?;
        }
        if host == HostApi::NativeHandles {
            lua.globals()
                .set(
                    "host_make_handle",
                    lua.create_function(|_, token: i32| {
                        Ok(EntityHandle(NativeEntityHandle::new(token)))
                    })
                    .map_err(|error| anyhow!("{error}"))?,
                )
                .map_err(|error| anyhow!("{error}"))?;
        }
        lua.load(source)
            .set_name("submission.lua")
            .exec()
            .map_err(|error| anyhow!("{error}"))?;
        let entry: Function = lua
            .globals()
            .get("run")
            .map_err(|error| anyhow!("{error}"))?;
        if host == HostApi::Reentrant {
            let nested = entry.clone();
            let reenter = lua
                .create_function(move |lua, (depth, failure): (i32, i32)| {
                    nested.call::<Value>((depth, lua.create_sequence_from([failure])?))
                })
                .map_err(|error| anyhow!("{error}"))?;
            lua.globals()
                .set("host_reenter", reenter)
                .map_err(|error| anyhow!("{error}"))?;
        }
        run(&mut |input| {
            let build =
                |len, row: &mut dyn FnMut(usize) -> mlua::Result<Table>| -> mlua::Result<Table> {
                    let records = lua.create_table_with_capacity(len, 0)?;
                    for index in 0..len {
                        records.raw_set(index + 1, row(index)?)?;
                    }
                    Ok(records)
                };
            let items = match &input.items {
                Items::Integers(items) => lua
                    .create_sequence_from(items.iter().copied())
                    .map(Value::Table),
                Items::Events(rows) => {
                    build(rows.len(), &mut |i| lua.create_sequence_from(rows[i])).map(Value::Table)
                }
                Items::TextRows(rows) => build(rows.len(), &mut |i| {
                    lua.create_sequence_from(rows[i].iter().map(String::as_str))
                })
                .map(Value::Table),
                Items::FloatRows(rows) => {
                    build(rows.len(), &mut |i| lua.create_sequence_from(rows[i])).map(Value::Table)
                }
                Items::Bytes {
                    data,
                    borrowed: false,
                } => lua.create_string(&**data).map(Value::String),
                Items::Bytes {
                    data,
                    borrowed: true,
                } => lua
                    .create_userdata(ReadOnlyBytes(Arc::clone(data)))
                    .map(Value::UserData),
            }
            .map_err(|error| anyhow!("{error}"))?;
            if let Some(meter) = &meter {
                meter.set(80);
            }
            let text = matches!(input.items, Items::TextRows(_));
            if text {
                script_bench::input_ready();
            }
            let value: Value = entry
                .call((input.n, items))
                .map_err(|error| anyhow!("{error}"))?;
            match input.items {
                Items::TextRows(_) => {
                    script_bench::output_ready();
                    read_rows(value, read_text).map(Output::TextRows)
                }
                Items::FloatRows(_) => script_bench::vector_output(read_rows(value, read_float)?),
                _ => read_integer(value).map(Output::Integer),
            }
        })
    }

    fn load_package(files: &PackageFiles) -> Result<Box<dyn LoadedPackage>> {
        let mut package = LuaPackage {
            lua: package_vm()?,
            prepared: BTreeMap::new(),
        };
        for (name, source) in files {
            package.install_source(name, source)?;
        }
        Ok(Box::new(package))
    }
}

fn read_rows<T>(value: Value, field: impl Fn(Value) -> Result<T>) -> Result<Vec<Vec<T>>> {
    let Value::Table(rows) = value else {
        bail!("expected a table of rows")
    };
    rows.sequence_values::<Table>()
        .map(|row| {
            row.map_err(|error| anyhow!("{error}"))?
                .sequence_values::<Value>()
                .map(|value| field(value.map_err(|error| anyhow!("{error}"))?))
                .collect()
        })
        .collect()
}

fn read_text(value: Value) -> Result<String> {
    let Value::String(value) = value else {
        bail!("expected a string field")
    };
    Ok(value
        .to_str()
        .map_err(|error| anyhow!("{error}"))?
        .to_owned())
}

fn read_float(value: Value) -> Result<f64> {
    match value {
        Value::Number(value) => Ok(value),
        Value::Integer(value) => Ok(value as f64),
        _ => bail!("expected a numeric field"),
    }
}

struct LuaPackage {
    lua: Lua,
    prepared: BTreeMap<String, Vec<u8>>,
}

fn package_vm() -> Result<Lua> {
    (|| -> mlua::Result<Lua> {
        let lua = Lua::new_with(StdLib::PACKAGE | StdLib::MATH, LuaOptions::default())?;
        lua.globals().set(
            "host_step",
            lua.create_function(|_, (a, b): (i32, i32)| Ok(host_step(a, b)))?,
        )?;
        let package: Table = lua.globals().get("package")?;
        let searchers = if ADAPTER_ID == "luajit" {
            "loaders"
        } else {
            "searchers"
        };
        let preload: Function = package.get::<Table>(searchers)?.raw_get(1)?;
        package.set(searchers, lua.create_sequence_from([preload])?)?;
        Ok(lua)
    })()
    .map_err(|error| anyhow!("{error}"))
}

fn preload(lua: &Lua) -> mlua::Result<Table> {
    lua.globals().get::<Table>("package")?.get("preload")
}

fn run_module(lua: &Lua, module: &str, input: i32) -> Result<i32> {
    let value = (|| {
        let require: Function = lua.globals().get("require")?;
        let requested: Table = require.call(module)?;
        requested.get::<Function>("run")?.call(input)
    })()
    .map_err(|error| anyhow!("{error}"))?;
    read_integer(value)
}

impl LuaPackage {
    fn install_source(&mut self, name: &str, source: &str) -> Result<()> {
        (|| {
            let function = self
                .lua
                .load(source)
                .set_mode(ChunkMode::Text)
                .set_name(name)
                .into_function()?;
            let bytecode = function.dump(false);
            preload(&self.lua)?.set(name, function)?;
            self.prepared.insert(name.to_owned(), bytecode);
            Ok(())
        })()
        .map_err(|error: mlua::Error| anyhow!("{error}"))
    }
}

impl LoadedPackage for LuaPackage {
    fn call(&mut self, module: &str, input: i32) -> Result<i32> {
        run_module(&self.lua, module, input)
    }

    fn prepared_worker(&self, module: &str, input: i32) -> Result<i32> {
        let lua = package_vm()?;
        (|| -> mlua::Result<()> {
            let modules = preload(&lua)?;
            for (name, bytecode) in &self.prepared {
                let function = lua
                    .load(bytecode.as_slice())
                    .set_mode(ChunkMode::Binary)
                    .set_name(name)
                    .into_function()?;
                modules.set(name.as_str(), function)?;
            }
            Ok(())
        })()
        .map_err(|error| anyhow!("{error}"))?;
        run_module(&lua, module, input)
    }

    fn edit(&mut self, module: &str, source: &str, invalidate: &[String]) -> Result<()> {
        self.prepared.get(module).context("unknown edited module")?;
        self.install_source(module, source)?;
        (|| -> mlua::Result<()> {
            let loaded: Table = self.lua.globals().get::<Table>("package")?.get("loaded")?;
            for name in invalidate {
                loaded.set(name.as_str(), Value::Nil)?;
            }
            Ok(())
        })()
        .map_err(|error| anyhow!("{error}"))
    }
}
