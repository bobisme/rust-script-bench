use crate::ADAPTER_ID;
use anyhow::{Result, anyhow, bail};
use script_bench::{
    Engine, HostApi, Items, Output, ScriptCall, host_audit, host_authorize, host_command,
    host_lookup, host_step,
};
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    ptr::NonNull,
};

pub(crate) struct NativeScheme;

unsafe extern "C" {
    fn sb_load(
        source: *const c_char,
        host: c_int,
        error: *mut c_char,
        error_size: usize,
    ) -> *mut c_void;
    fn sb_call(
        entry: *mut c_void,
        n: i32,
        items: *const i32,
        count: usize,
        events: c_int,
        result: *mut i32,
        error: *mut c_char,
        error_size: usize,
    ) -> std::ffi::c_int;
    fn sb_call_rows(
        entry: *mut c_void,
        n: i32,
        rows: *const Row,
        count: usize,
        sink: extern "C" fn(*mut c_void, *const c_char, usize),
        context: *mut c_void,
        error: *mut c_char,
        error_size: usize,
    ) -> c_int;
    fn sb_call_vectors(
        entry: *mut c_void,
        n: i32,
        rows: *const [f64; 6],
        count: usize,
        result: *mut [f64; 2],
        error: *mut c_char,
        error_size: usize,
    ) -> c_int;
    fn sb_release(entry: *mut c_void);
}

#[unsafe(no_mangle)]
extern "C" fn sb_input_ready() {
    script_bench::input_ready();
}

#[unsafe(no_mangle)]
extern "C" fn sb_output_ready() {
    script_bench::output_ready();
}

#[unsafe(no_mangle)]
extern "C" fn sb_host_step(value: i32, index: i32) -> i32 {
    host_step(value, index)
}

#[unsafe(no_mangle)]
extern "C" fn sb_host_authorize(sender: i32, proposed: i32) -> i32 {
    host_authorize(sender, proposed)
}

#[unsafe(no_mangle)]
extern "C" fn sb_host_audit(index: i32, balance: i32) -> i32 {
    host_audit(index, balance)
}

#[unsafe(no_mangle)]
extern "C" fn sb_host_lookup(worker: i32, field: i32) -> i32 {
    host_lookup(worker, field)
}

#[unsafe(no_mangle)]
extern "C" fn sb_host_command(worker: i32, command: i32) -> i32 {
    host_command(worker, command)
}

#[repr(C)]
struct Field {
    data: *const c_char,
    length: usize,
}

#[repr(C)]
struct Row {
    fields: *const Field,
    count: usize,
}

#[derive(Default)]
struct Decoded {
    rows: Vec<Vec<String>>,
    invalid: bool,
}

extern "C" fn text_sink(context: *mut c_void, data: *const c_char, length: usize) {
    // The shims call synchronously with the supplied Decoded pointer and either
    // a row marker or a live UTF-8 buffer covering length bytes.
    let decoded = unsafe { &mut *context.cast::<Decoded>() };
    if data.is_null() {
        decoded.rows.push(Vec::new());
    } else {
        let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), length) };
        if let (Some(row), Ok(field)) = (decoded.rows.last_mut(), std::str::from_utf8(bytes)) {
            row.push(field.to_owned());
        } else {
            decoded.invalid = true;
        }
    }
}

fn call_rows(entry: &Entry, n: i32, rows: &[Vec<String>], error: &mut [u8]) -> Result<Output> {
    let fields: Vec<Vec<_>> = rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|field| Field {
                    data: field.as_ptr().cast(),
                    length: field.len(),
                })
                .collect()
        })
        .collect();
    let rows: Vec<_> = fields
        .iter()
        .map(|row| Row {
            fields: row.as_ptr(),
            count: row.len(),
        })
        .collect();
    let mut decoded = Decoded::default();
    // The entry, strings, and row descriptors stay live throughout the call.
    let success = unsafe {
        sb_call_rows(
            entry.0.as_ptr(),
            n,
            rows.as_ptr(),
            rows.len(),
            text_sink,
            std::ptr::from_mut(&mut decoded).cast(),
            error.as_mut_ptr().cast(),
            error.len(),
        )
    };
    if success == 0 {
        bail!("{}", diagnostic(error));
    }
    if decoded.invalid {
        bail!("invalid UTF-8 result");
    }
    Ok(Output::TextRows(decoded.rows))
}

struct Entry(NonNull<c_void>);

impl Drop for Entry {
    fn drop(&mut self) {
        // The shim returned this owned, rooted entry from sb_load.
        unsafe { sb_release(self.0.as_ptr()) };
    }
}

fn diagnostic(buffer: &[u8]) -> String {
    CStr::from_bytes_until_nul(buffer).map_or_else(
        |_| String::new(),
        |message| message.to_string_lossy().into_owned(),
    )
}

impl Engine for NativeScheme {
    const ID: &'static str = ADAPTER_ID;
    const NAME: &'static str = "Scheme";
    const RUNTIME: &'static str = env!("SCHEME_RUNTIME");
    const PROCESS_GLOBAL: bool = true;
    const METER: Option<&'static str> = Some(crate::METER);
    const ENTRY: &'static str = "Define a top-level procedure (define (run n items) ...). The host passes items as a Scheme list of exact integers.";
    const CALLBACK: &'static str = "(host-step item index)";

    script_bench::workloads!("scheme", "scm");

    fn with_script<T>(
        source: &str,
        host: HostApi,
        run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T> {
        let source = CString::new(format!("(begin\n{source}\nrun\n)"))?;
        let mut error = [0u8; 512];
        // The shim copies/parses this source before returning and writes at most
        // the supplied error buffer capacity.
        let entry = unsafe {
            sb_load(
                source.as_ptr(),
                host as c_int,
                error.as_mut_ptr().cast(),
                error.len(),
            )
        };
        let entry = Entry(NonNull::new(entry).ok_or_else(|| anyhow!("{}", diagnostic(&error)))?);
        run(&mut |input| {
            let mut result = 0;
            let (items, count, events) = match &input.items {
                Items::Bytes { .. } => bail!("no byte-buffer binding"),
                Items::Integers(items) => (items.as_ptr(), items.len(), 0),
                Items::Events(items) => (items.as_ptr().cast(), items.len(), 1),
                Items::TextRows(rows) => return call_rows(&entry, input.n, rows, &mut error),
                Items::FloatRows(rows) => {
                    let mut result = vec![[0.0; 2]; rows.len()];
                    // The shim may write at most one vector for each input row.
                    let success = unsafe {
                        sb_call_vectors(
                            entry.0.as_ptr(),
                            input.n,
                            rows.as_ptr(),
                            rows.len(),
                            result.as_mut_ptr(),
                            error.as_mut_ptr().cast(),
                            error.len(),
                        )
                    };
                    if success == 0 {
                        bail!("{}", diagnostic(&error));
                    }
                    return Ok(Output::FloatRows(result));
                }
            };
            // The entry stays rooted for the call. The shim reads the item
            // slice and writes only within the result and error buffers.
            let success = unsafe {
                sb_call(
                    entry.0.as_ptr(),
                    input.n,
                    items,
                    count,
                    events,
                    &mut result,
                    error.as_mut_ptr().cast(),
                    error.len(),
                )
            };
            if success == 0 {
                bail!("{}", diagnostic(&error));
            }
            Ok(Output::Integer(result))
        })
    }
}
