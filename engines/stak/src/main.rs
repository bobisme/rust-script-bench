use anyhow::{Context, Result, bail};
use script_bench::{
    Engine, Items, ScriptCall, host_audit, host_authorize, host_step, integer_result,
};
use stak_device::VoidDevice;
use stak_file::VoidFileSystem;
use stak_process_context::VoidProcessContext;
use stak_r7rs::{SmallError, SmallPrimitiveSet};
use stak_time::VoidClock;
use stak_vm::{Error, Memory, Number, PrimitiveSet, Value, Vm};
use std::{
    cell::RefCell,
    future::{Future, poll_fn},
    pin::pin,
    task::{Context as TaskContext, Poll, Waker},
};

struct StakEngine;

const HEAP_VALUES: usize = 1 << 18;
const REQUEST: usize = 1001;
const COMPLETE: usize = 1002;
const HOST_STEP: usize = 1003;
const HOST_AUTHORIZE: usize = 1004;
const HOST_AUDIT: usize = 1005;

struct Exchange {
    n: Option<i32>,
    items: Items,
    result: Option<i32>,
}

struct HostPrimitives<'a> {
    standard: SmallPrimitiveSet<VoidDevice, VoidFileSystem, VoidProcessContext, VoidClock>,
    exchange: &'a RefCell<Exchange>,
}

fn read_integer(value: Value) -> Result<i32, Error> {
    let number = value.to_number().ok_or(Error::NumberExpected)?;
    integer_result(number.to_f64()).map_err(|_| Error::NumberExpected)
}

impl PrimitiveSet<Vec<Value>> for HostPrimitives<'_> {
    type Error = SmallError;

    async fn operate(
        &mut self,
        memory: &mut Memory<Vec<Value>>,
        primitive: usize,
    ) -> Result<(), SmallError> {
        match primitive {
            REQUEST => {
                // A pending request returns control to Rust while preserving
                // the live VM and the compiled Scheme procedure.
                poll_fn(|_| {
                    let mut exchange = self.exchange.borrow_mut();
                    let Some(n) = exchange.n.take() else {
                        return Poll::Pending;
                    };
                    Poll::Ready(push_input(memory, n, &exchange.items))
                })
                .await?;
            }
            COMPLETE => {
                let value = memory.top()?;
                self.exchange.borrow_mut().result = Some(read_integer(value)?);
            }
            HOST_STEP | HOST_AUTHORIZE | HOST_AUDIT => {
                let [value, index] = memory.pop_many()?;
                let callback = match primitive {
                    HOST_STEP => host_step,
                    HOST_AUTHORIZE => host_authorize,
                    _ => host_audit,
                };
                let result = callback(read_integer(value)?, read_integer(index)?);
                memory.push(Number::from_i64(i64::from(result)).into())?;
            }
            _ => self.standard.operate(memory, primitive).await?,
        }
        Ok(())
    }
}

fn push_input(memory: &mut Memory<Vec<Value>>, n: i32, items: &Items) -> Result<(), Error> {
    let integer = |value| Number::from_i64(i64::from(value)).into();
    let mut list = memory.null()?;
    match items {
        Items::Integers(items) => {
            for &item in items.iter().rev() {
                list = memory.cons(integer(item), list)?;
            }
        }
        Items::Events(events) => {
            // Root the outer list while allocating each record in the moving heap.
            memory.push(list.into())?;
            for event in events.iter().rev() {
                let mut record = memory.null()?;
                for &field in event.iter().rev() {
                    record = memory.cons(integer(field), record)?;
                }
                list = memory.cons(record.into(), memory.top()?.assume_cons())?;
                memory.set_top(list.into())?;
            }
            list = memory.pop()?.assume_cons();
        }
    }
    let arguments = memory.cons(integer(n), list)?;
    memory.push(arguments.into())
}

impl Engine for StakEngine {
    const ID: &'static str = "stak";
    const NAME: &'static str = "Scheme";
    const RUNTIME: &'static str = "Stak Scheme 0.12.35 (R7RS-small)";
    const SCORE_COMPILE_TIMEOUT_MS: Option<u64> = Some(15_000);
    const ENTRY: &'static str = "Define a top-level procedure (define (run n items) ...). The host supplies the R7RS base library and items as a Scheme list of integers.";
    const CALLBACK: &'static str = "(host-step item index)";

    fn workload(name: &str) -> &'static str {
        match name {
            "dispatch" => include_str!("../../../workloads/scheme/dispatch.scm"),
            "arithmetic" => include_str!("../../../workloads/scheme/arithmetic.scm"),
            "histogram" => include_str!("../../../workloads/scheme/histogram.scm"),
            "host-calls" => include_str!("../../../workloads/scheme/host-calls.scm"),
            _ => unreachable!("unknown workload"),
        }
    }

    fn with_script<T>(
        source: &str,
        events: bool,
        run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T> {
        Self::with_bytecode(&Self::compile_script(source, events)?, run)
    }

    fn compile_script(source: &str, events: bool) -> Result<Vec<u8>> {
        let event_api = if events {
            format!("(import (scheme cxr))
                     (define (host-authorize sender proposed) ((primitive {HOST_AUTHORIZE}) sender proposed))
                     (define (host-audit index balance) ((primitive {HOST_AUDIT}) index balance))")
        } else {
            String::new()
        };
        let source = format!(
            "(import (scheme base) (only (stak base) primitive))
             (define (host-step value index) ((primitive {HOST_STEP}) value index))
             {event_api}
             {source}
             (unless (procedure? run) (error \"run must be a procedure\"))
             (let ((request (primitive {REQUEST})) (complete (primitive {COMPLETE})))
               (let loop ()
                 (let ((args (request)))
                   (complete (run (car args) (cdr args))))
                 (loop)))"
        );
        let mut bytecode = Vec::new();
        stak_compiler::compile_r7rs(source.as_bytes(), &mut bytecode)
            .context("compile Scheme source")?;
        Ok(bytecode)
    }

    fn with_bytecode<T>(
        bytecode: &[u8],
        run: impl FnOnce(&mut ScriptCall<'_>) -> Result<T>,
    ) -> Result<T> {
        let exchange = RefCell::new(Exchange {
            n: None,
            items: Items::Integers(Vec::new()),
            result: None,
        });
        let mut vm = Vm::new(
            vec![Value::default(); HEAP_VALUES],
            HostPrimitives {
                standard: SmallPrimitiveSet::new(
                    VoidDevice::new(),
                    VoidFileSystem::new(),
                    VoidProcessContext::new(),
                    VoidClock::new(),
                ),
                exchange: &exchange,
            },
        )?;
        let mut program = pin!(vm.run_async(bytecode.iter().copied()));
        let mut context = TaskContext::from_waker(Waker::noop());
        let mut resume = || match program.as_mut().poll(&mut context) {
            Poll::Pending => Ok(()),
            Poll::Ready(Ok(())) => bail!("Stak program stopped before requesting input"),
            Poll::Ready(Err(error)) => Err(error.into()),
        };
        resume().context("initialize Scheme program")?;

        run(&mut |input| {
            {
                let mut exchange = exchange.borrow_mut();
                exchange.n = Some(input.n);
                match (&mut exchange.items, &input.items) {
                    (Items::Integers(target), Items::Integers(source)) => target.clone_from(source),
                    (Items::Events(target), Items::Events(source)) => target.clone_from(source),
                    (target, source) => *target = source.clone(),
                }
            }
            resume()?;
            exchange
                .borrow_mut()
                .result
                .take()
                .context("Stak program did not return a result")
        })
    }
}

fn main() -> Result<()> {
    script_bench::run::<StakEngine>()
}
