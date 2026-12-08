#![forbid(unsafe_code)]

use anyhow::{Context, Result, bail, ensure};
use scheme::{Engine as Scheme, Procedure, Value};
use script_bench::{
    Engine, HostApi, Items, Output, ScriptCall, host_audit, host_authorize, host_command,
    host_lookup, host_step,
};

struct Adapter;

impl Engine for Adapter {
    const ID: &'static str = "bobs-scheme";
    const NAME: &'static str = "Scheme";
    const RUNTIME: &'static str = "Bob's Scheme 0.1.0";
    const METER: Option<&'static str> = Some("Scheme VM instruction budget (8000 instructions)");
    const ENTRY: &'static str = "Define a top-level procedure (define (run n items) ...). The host passes items as a Scheme list of exact integers.";
    const CALLBACK: &'static str = "(host-step item index)";

    script_bench::workloads!("scheme", "scm");

    fn with_script<T>(
        source: &str,
        host: HostApi,
        run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T> {
        let mut engine = Scheme::new();
        engine.register_i32("host-step", host_step);
        if host.has_ledger() {
            engine.eval("(import (scheme cxr))")?;
            engine.register_i32("host-authorize", host_authorize);
            engine.register_i32("host-audit", host_audit);
        }
        if host == HostApi::Gameplay {
            engine.register_i32("host-lookup", host_lookup);
            engine.register_i32("host-command", host_command);
        }
        engine.eval(source)?;
        let entry = engine.procedure("run")?;
        if host == HostApi::MeteredLedger {
            engine.set_instruction_limit(Some(8000));
        }
        let mut structured_calls = 0;
        run(&mut |input| {
            let output = match &input.items {
                Items::Bytes { .. } => anyhow::bail!("no byte-buffer binding"),
                Items::Integers(items) => {
                    let result = engine.call_i32_list(entry, input.n, items)?;
                    return Ok(Output::Integer(
                        i32::try_from(result).context("expected a 32-bit integer")?,
                    ));
                }
                Items::Events(events) => {
                    let result = engine.call_i32_events(entry, input.n, events)?;
                    return Ok(Output::Integer(
                        i32::try_from(result).context("expected a 32-bit integer")?,
                    ));
                }
                Items::TextRows(rows) => {
                    Output::TextRows(text_rows(&mut engine, entry, input.n, rows)?)
                }
                Items::FloatRows(rows) => float_rows(&mut engine, entry, input.n, rows)?,
            };
            structured_calls += 1;
            // The pinned API leaves collection of generic calls to its caller.
            if structured_calls % 16 == 0 {
                engine.collect(&[], &[entry]);
            }
            Ok(output)
        })
    }
}

fn main() -> Result<()> {
    script_bench::run::<Adapter>()
}

// The pinned engine provides generic list construction, but no public string
// constructor or list/string accessors. Use Scheme's constructor and datum writer.
fn text_rows(
    engine: &mut Scheme,
    entry: Procedure,
    n: i32,
    rows: &[Vec<String>],
) -> Result<Vec<Vec<String>>> {
    let list_to_string = engine.procedure("list->string")?;
    let mut input = Value::Nil;
    for row in rows.iter().rev() {
        let mut record = Value::Nil;
        for field in row.iter().rev() {
            let chars = engine.list(field.chars().map(Value::Character));
            let value = engine.call(list_to_string, &[chars])?;
            record = engine.cons(value, record);
        }
        input = engine.cons(record, input);
    }
    script_bench::input_ready();
    let result = engine.call(entry, &[Value::Integer(i64::from(n)), input])?;
    script_bench::output_ready();
    decode_rows(&engine.write(result)?)
}

fn decode_rows(mut text: &str) -> Result<Vec<Vec<String>>> {
    let mut rows = Vec::new();
    text = text
        .strip_prefix('(')
        .context("expected a list of text rows")?;
    while let Some(rest) = text.trim_start().strip_prefix('(') {
        text = rest;
        let mut row = Vec::new();
        while let Some(rest) = text.trim_start().strip_prefix('"') {
            let (field, next) = decode_string(rest)?;
            row.push(field);
            text = next;
        }
        text = text
            .trim_start()
            .strip_prefix(')')
            .context("expected end of text row")?;
        rows.push(row);
    }
    ensure!(text.trim_start() == ")", "expected end of text rows");
    Ok(rows)
}

fn decode_string(text: &str) -> Result<(String, &str)> {
    let mut chars = text.char_indices();
    let mut field = String::new();
    while let Some((index, ch)) = chars.next() {
        match ch {
            '"' => return Ok((field, &text[index + 1..])),
            '\\' => match chars.next().map(|(_, escaped)| escaped) {
                Some('\\') => field.push('\\'),
                Some('"') => field.push('"'),
                Some('n') => field.push('\n'),
                Some('r') => field.push('\r'),
                Some('t') => field.push('\t'),
                Some('x') => {
                    let start = chars.as_str();
                    let (digits, _) = start.split_once(';').context("invalid character escape")?;
                    let value = u32::from_str_radix(digits, 16)?;
                    field.push(char::from_u32(value).context("invalid Unicode scalar")?);
                    chars.nth(digits.len());
                }
                _ => bail!("invalid string escape"),
            },
            _ => field.push(ch),
        }
    }
    bail!("unterminated string field")
}

fn float_rows(engine: &mut Scheme, entry: Procedure, n: i32, rows: &[[f64; 6]]) -> Result<Output> {
    let mut input = Value::Nil;
    for row in rows.iter().rev() {
        let row = engine.list(row.iter().copied().map(Value::Float));
        input = engine.cons(row, input);
    }
    let result = engine.call(entry, &[Value::Integer(i64::from(n)), input])?;
    let datum = engine.write(result)?;
    let mut text = datum.strip_prefix('(').context("expected vector rows")?;
    let mut rows = Vec::new();
    while let Some(rest) = text.trim_start().strip_prefix('(') {
        let (pair, remaining) = rest.split_once(')').context("unterminated vector")?;
        rows.push(
            pair.split_whitespace()
                .map(str::parse)
                .collect::<std::result::Result<_, _>>()?,
        );
        text = remaining;
    }
    ensure!(text.trim() == ")", "expected end of vector rows");
    script_bench::vector_output(rows)
}
