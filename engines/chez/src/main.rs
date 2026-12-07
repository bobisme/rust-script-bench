#[path = "../../native-scheme.rs"]
mod adapter;

const ADAPTER_ID: &str = "chez";

const METER: &str = "Chez make-engine timer (8000 ticks)";

fn main() -> anyhow::Result<()> {
    script_bench::run::<adapter::NativeScheme>()
}
