mod adapter;

const ADAPTER_ID: &str = "lua";
const RUNTIME: &str = "Lua 5.4 (mlua 0.11.6)";

fn main() -> anyhow::Result<()> {
    script_bench::run::<adapter::LuaEngine>()
}
