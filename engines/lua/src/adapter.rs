use crate::{ADAPTER_ID, RUNTIME};
use anyhow::{Result, anyhow};
use mlua::{Function, Lua, Value};
use script_bench::{
    Engine, Items, ScriptCall, host_audit, host_authorize, host_step, integer_result,
};

pub(crate) struct LuaEngine;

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
    const ENTRY: &'static str = "Define a global function named run(n, items). The host passes items as a dense 1-based table of integers.";
    const CALLBACK: &'static str = "host_step(item, index)";

    fn workload(name: &str) -> &'static str {
        match name {
            "dispatch" => include_str!("../../../workloads/lua/dispatch.lua"),
            "arithmetic" => include_str!("../../../workloads/lua/arithmetic.lua"),
            "histogram" => include_str!("../../../workloads/lua/histogram.lua"),
            "host-calls" => include_str!("../../../workloads/lua/host-calls.lua"),
            _ => unreachable!("unknown workload"),
        }
    }

    fn with_script<T>(
        source: &str,
        events: bool,
        run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T> {
        let lua = Lua::new();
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
        if events {
            register("host_authorize", host_authorize).map_err(|error| anyhow!("{error}"))?;
            register("host_audit", host_audit).map_err(|error| anyhow!("{error}"))?;
        }
        lua.load(source)
            .set_name("submission.lua")
            .exec()
            .map_err(|error| anyhow!("{error}"))?;
        let entry: Function = lua
            .globals()
            .get("run")
            .map_err(|error| anyhow!("{error}"))?;
        run(&mut |input| {
            let items = (|| match &input.items {
                Items::Integers(items) => lua.create_sequence_from(items.iter().copied()),
                Items::Events(events) => {
                    let records = lua.create_table_with_capacity(events.len(), 0)?;
                    for (index, &event) in events.iter().enumerate() {
                        records.raw_set(index + 1, lua.create_sequence_from(event)?)?;
                    }
                    Ok(records)
                }
            })()
            .map_err(|error| anyhow!("{error}"))?;
            let value: Value = entry
                .call((input.n, items))
                .map_err(|error| anyhow!("{error}"))?;
            read_integer(value)
        })
    }
}
