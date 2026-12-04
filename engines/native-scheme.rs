use crate::ADAPTER_ID;
use anyhow::{Result, anyhow, bail};
use script_bench::{Engine, Items, ScriptCall, host_audit, host_authorize, host_step};
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    ptr::NonNull,
};

pub(crate) struct NativeScheme;

unsafe extern "C" {
    fn sb_load(
        source: *const c_char,
        events: c_int,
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
    fn sb_release(entry: *mut c_void);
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
    const ENTRY: &'static str = "Define a top-level procedure (define (run n items) ...). The host passes items as a Scheme list of exact integers.";
    const CALLBACK: &'static str = "(host-step item index)";

    fn workload(name: &str) -> &'static str {
        match name {
            "dispatch" => include_str!("../workloads/scheme/dispatch.scm"),
            "arithmetic" => include_str!("../workloads/scheme/arithmetic.scm"),
            "histogram" => include_str!("../workloads/scheme/histogram.scm"),
            "host-calls" => include_str!("../workloads/scheme/host-calls.scm"),
            _ => unreachable!("unknown workload"),
        }
    }

    fn with_script<T>(
        source: &str,
        events: bool,
        run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T> {
        let source = CString::new(format!("(begin\n{source}\nrun\n)"))?;
        let mut error = [0u8; 512];
        // The shim copies/parses this source before returning and writes at most
        // the supplied error buffer capacity.
        let entry = unsafe {
            sb_load(
                source.as_ptr(),
                events.into(),
                error.as_mut_ptr().cast(),
                error.len(),
            )
        };
        let entry = Entry(NonNull::new(entry).ok_or_else(|| anyhow!("{}", diagnostic(&error)))?);
        run(&mut |input| {
            let mut result = 0;
            let (items, count, events) = match &input.items {
                Items::Integers(items) => (items.as_ptr(), items.len(), 0),
                Items::Events(items) => (items.as_ptr().cast(), items.len(), 1),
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
            Ok(result)
        })
    }
}
