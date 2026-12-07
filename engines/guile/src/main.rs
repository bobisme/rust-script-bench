#[path = "../../native-scheme.rs"]
mod adapter;

const ADAPTER_ID: &str = "guile";

const METER: &str = "Guile call-with-time-limit (2 ms wall clock)";

fn main() -> anyhow::Result<()> {
    script_bench::run::<adapter::NativeScheme>()
}
