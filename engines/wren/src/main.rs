use anyhow::{Context, Result, bail, ensure};
use script_bench::{
    Engine, Items, ScriptCall, host_audit, host_authorize, host_step, integer_result,
};
use std::{
    cell::RefCell,
    ffi::{CStr, CString, c_char, c_int},
    fmt::Write as _,
    mem::MaybeUninit,
    ptr::{NonNull, from_ref},
};
use wrenlet_sys as wren;

struct WrenEngine;

struct Vm {
    raw: NonNull<wren::WrenVM>,
    diagnostics: Box<RefCell<String>>,
}

impl Vm {
    fn new() -> Result<Self> {
        let diagnostics = Box::new(RefCell::new(String::new()));
        let mut config = MaybeUninit::uninit();
        // Wren initializes the entire configuration and copies it on VM creation.
        let raw = unsafe {
            wren::wrenInitConfiguration(config.as_mut_ptr());
            let mut config = config.assume_init();
            config.bindForeignMethodFn = Some(bind_host_method);
            config.errorFn = Some(report_error);
            config.userData = from_ref(&*diagnostics).cast_mut().cast();
            wren::wrenNewVM(&mut config)
        };
        Ok(Self {
            raw: NonNull::new(raw).context("could not create a Wren VM")?,
            diagnostics,
        })
    }

    fn check(&self, status: wren::WrenInterpretResult) -> Result<()> {
        if status == wren::WrenInterpretResult::WREN_RESULT_SUCCESS {
            return Ok(());
        }
        let diagnostic = self.diagnostics.take();
        ensure!(!diagnostic.is_empty(), "Wren failed with {status:?}");
        bail!("{}", diagnostic.trim_end());
    }
}

impl Drop for Vm {
    fn drop(&mut self) {
        // All handles borrow this VM and have already been released.
        unsafe { wren::wrenFreeVM(self.raw.as_ptr()) };
    }
}

struct Handle<'vm> {
    vm: &'vm Vm,
    raw: NonNull<wren::WrenHandle>,
}

impl Drop for Handle<'_> {
    fn drop(&mut self) {
        // This handle was allocated by the borrowed VM.
        unsafe { wren::wrenReleaseHandle(self.vm.raw.as_ptr(), self.raw.as_ptr()) };
    }
}

unsafe extern "C" fn bind_host_method(
    _: *mut wren::WrenVM,
    module: *const c_char,
    class: *const c_char,
    is_static: bool,
    signature: *const c_char,
) -> wren::WrenForeignMethodFn {
    // The binding callback receives non-null, NUL-terminated identifiers from Wren.
    let (module, class, signature) = unsafe {
        (
            CStr::from_ptr(module),
            CStr::from_ptr(class),
            CStr::from_ptr(signature),
        )
    };
    if is_static && module == c"submission" && class == c"Host" {
        return match signature {
            sig if sig == c"step(_,_)" => Some(step),
            sig if sig == c"authorize(_,_)" => Some(authorize),
            sig if sig == c"audit(_,_)" => Some(audit),
            _ => None,
        };
    }
    None
}

unsafe extern "C" fn report_error(
    vm: *mut wren::WrenVM,
    _: wren::WrenErrorType,
    module: *const c_char,
    line: c_int,
    message: *const c_char,
) {
    // The boxed diagnostics outlive the VM. Wren supplies a message and an
    // optional module name as C strings valid for the duration of the callback.
    unsafe {
        let diagnostics = &*wren::wrenGetUserData(vm).cast::<RefCell<String>>();
        let mut diagnostics = diagnostics.borrow_mut();
        let message = CStr::from_ptr(message).to_string_lossy();
        if !module.is_null() {
            let module = CStr::from_ptr(module).to_string_lossy();
            let _ = writeln!(diagnostics, "{module}:{line}: {message}");
        } else {
            let _ = writeln!(diagnostics, "{message}");
        }
    }
}

unsafe extern "C" fn step(vm: *mut wren::WrenVM) {
    unsafe { call_host(vm, host_step, c"Host.step expects two 32-bit integers") };
}

unsafe extern "C" fn authorize(vm: *mut wren::WrenVM) {
    unsafe {
        call_host(
            vm,
            host_authorize,
            c"Host.authorize expects two 32-bit integers",
        )
    };
}

unsafe extern "C" fn audit(vm: *mut wren::WrenVM) {
    unsafe { call_host(vm, host_audit, c"Host.audit expects two 32-bit integers") };
}

unsafe fn call_host(vm: *mut wren::WrenVM, callback: fn(i32, i32) -> i32, error: &CStr) {
    // Wren allocates slots 0 through 2 for the receiver and two arguments.
    unsafe {
        let value = read_integer(vm, 1);
        let index = read_integer(vm, 2);
        if let (Ok(value), Ok(index)) = (value, index) {
            wren::wrenSetSlotDouble(vm, 0, f64::from(callback(value, index)));
        } else {
            wren::wrenSetSlotString(vm, 0, error.as_ptr());
            wren::wrenAbortFiber(vm, 0);
        }
    }
}

// The caller must supply a live VM with this slot available.
unsafe fn read_integer(vm: *mut wren::WrenVM, slot: c_int) -> Result<i32> {
    unsafe {
        ensure!(
            wren::wrenGetSlotType(vm, slot) == wren::WrenType::WREN_TYPE_NUM,
            "expected a numeric value"
        );
        integer_result(wren::wrenGetSlotDouble(vm, slot))
    }
}

impl Engine for WrenEngine {
    const ID: &'static str = "wren";
    const NAME: &'static str = "Wren";
    const RUNTIME: &'static str = "Wren 0.4.0 (wrenlet-sys 0.1.0)";
    const ENTRY: &'static str = "Define class Bench with a static run(n, items) method. The host passes items as a 0-based Wren List of integers.";
    const CALLBACK: &'static str = "Host.step(item, index)";

    fn workload(name: &str) -> &'static str {
        match name {
            "dispatch" => include_str!("../../../workloads/wren/dispatch.wren"),
            "arithmetic" => include_str!("../../../workloads/wren/arithmetic.wren"),
            "histogram" => include_str!("../../../workloads/wren/histogram.wren"),
            "host-calls" => include_str!("../../../workloads/wren/host-calls.wren"),
            _ => unreachable!("unknown workload"),
        }
    }

    fn with_script<T>(
        source: &str,
        events: bool,
        run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T> {
        let vm = Vm::new()?;
        let raw = vm.raw.as_ptr();
        let module = c"submission".as_ptr();
        let name = c"Bench".as_ptr();
        let event_methods = if events {
            "    foreign static authorize(sender, proposed)\n    foreign static audit(index, balance)\n"
        } else {
            ""
        };
        let source = CString::new(format!(
            "class Host {{\n    foreign static step(value, index)\n{event_methods}}}\n{source}"
        ))?;
        // Source and identifiers remain live through the calls. The variable is
        // checked before lookup, and slot 0 exists before we store it there.
        let (class, method) = unsafe {
            vm.check(wren::wrenInterpret(raw, module, source.as_ptr()))?;
            ensure!(
                wren::wrenHasVariable(raw, module, name),
                "missing Bench class"
            );
            wren::wrenEnsureSlots(raw, 1);
            wren::wrenGetVariable(raw, module, name, 0);
            let class = Handle {
                vm: &vm,
                raw: NonNull::new(wren::wrenGetSlotHandle(raw, 0))
                    .context("missing Bench handle")?,
            };
            let method = Handle {
                vm: &vm,
                raw: NonNull::new(wren::wrenMakeCallHandle(raw, c"run(_,_)".as_ptr()))
                    .context("missing run handle")?,
            };
            (class, method)
        };

        run(&mut |input| {
            // Slots 0-2 carry the receiver and arguments, and slot 3 is
            // scratch space for appending to the list in slot 2.
            unsafe {
                wren::wrenEnsureSlots(raw, 4);
                wren::wrenSetSlotHandle(raw, 0, class.raw.as_ptr());
                wren::wrenSetSlotDouble(raw, 1, f64::from(input.n));
                wren::wrenSetSlotNewList(raw, 2);
                match &input.items {
                    Items::Integers(items) => {
                        for &item in items {
                            wren::wrenSetSlotDouble(raw, 3, f64::from(item));
                            wren::wrenInsertInList(raw, 2, -1, 3);
                        }
                    }
                    Items::Events(events) => {
                        wren::wrenEnsureSlots(raw, 5);
                        for event in events {
                            wren::wrenSetSlotNewList(raw, 3);
                            for &field in event {
                                wren::wrenSetSlotDouble(raw, 4, f64::from(field));
                                wren::wrenInsertInList(raw, 3, -1, 4);
                            }
                            wren::wrenInsertInList(raw, 2, -1, 3);
                        }
                    }
                }
                vm.check(wren::wrenCall(raw, method.raw.as_ptr()))?;
                ensure!(
                    wren::wrenGetSlotCount(raw) > 0,
                    "Wren did not return a value"
                );
                read_integer(raw, 0)
            }
        })
    }
}

fn main() -> Result<()> {
    script_bench::run::<WrenEngine>()
}
