#[path = "../../native-scheme.rs"]
mod adapter;

const ADAPTER_ID: &str = "chez";

fn main() -> anyhow::Result<()> {
    script_bench::run::<adapter::NativeScheme>()
}
