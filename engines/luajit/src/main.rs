#[path = "../../lua/src/adapter.rs"]
mod adapter;

const ADAPTER_ID: &str = "luajit";
const RUNTIME: &str = "LuaJIT 2.1 (mlua 0.11.6)";

fn main() -> anyhow::Result<()> {
    script_bench::run::<adapter::LuaEngine>()
}
