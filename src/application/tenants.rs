use super::{Profile, elapsed_ns, integer};
use crate::{Engine, HostApi, Input, Items, ScriptCall};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    env, fs,
    io::{self, BufRead, BufReader, BufWriter, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    time::Instant,
};

const TENANTS: usize = 256;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
struct Version {
    tenant: usize,
    revision: usize,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
struct Request {
    version: Version,
    payload: [i32; 3],
    updated: bool,
}

impl Request {
    fn expected(self) -> i32 {
        let [parcels, weight, zone] = self.payload;
        let (tenant, revision) = (self.version.tenant as i32, self.version.revision as i32);
        let surcharge = if weight > 8 + tenant % 13 {
            (weight - 8 - tenant % 13) * (3 + revision)
        } else {
            0
        };
        17 + tenant * 3 + parcels * (4 + tenant % 5) + zone * 5 + surcharge + revision
    }
}

#[derive(Deserialize, Serialize)]
enum Message {
    Request { request: Request, reload: bool },
    Stop,
}

#[derive(Deserialize, Serialize)]
struct Reply {
    value: i32,
    prepare_ns: Option<f64>,
    evaluate_ns: f64,
}

fn send(out: &mut impl Write, message: &impl Serialize) -> Result<()> {
    serde_json::to_writer(&mut *out, message)?;
    out.write_all(b"\n")?;
    out.flush()?;
    Ok(())
}

fn receive<T: DeserializeOwned>(input: &mut impl BufRead, buffer: &mut String) -> Result<T> {
    buffer.clear();
    ensure!(
        input.read_line(buffer)? > 0,
        "tenant worker closed its stream"
    );
    Ok(serde_json::from_str(buffer)?)
}

fn evaluate(call: &mut ScriptCall<'_>, request: Request, prepare_ns: Option<f64>) -> Result<Reply> {
    let input = Input {
        n: 0,
        items: Items::Integers(request.payload.to_vec()),
    };
    let start = Instant::now();
    let value = integer(call(&input)?)?;
    Ok(Reply {
        value,
        prepare_ns,
        evaluate_ns: elapsed_ns(start),
    })
}

pub(crate) fn worker<E: Engine>(prepared: Option<&Path>) -> Result<()> {
    let bytecode = prepared.map(fs::read).transpose()?;
    let mut input = io::stdin().lock();
    let mut out = io::stdout().lock();
    let mut buffer = String::new();
    send(&mut out, &"ready")?;
    let mut message = receive(&mut input, &mut buffer)?;
    loop {
        let request = match message {
            Message::Request {
                request,
                reload: true,
            } => request,
            Message::Stop => return Ok(()),
            Message::Request { reload: false, .. } => {
                anyhow::bail!("first request requires a loaded policy")
            }
        };
        let version = request.version;
        let start = Instant::now();
        let initialize_and_serve = |call: &mut ScriptCall<'_>| {
            if bytecode.is_some() {
                let bind = Input {
                    n: -1,
                    items: Items::Integers(vec![version.tenant as i32, version.revision as i32]),
                };
                ensure!(
                    integer(call(&bind)?)? == 0,
                    "prepared tenant binding was rejected"
                );
            }
            let ns = elapsed_ns(start);
            send(&mut out, &evaluate(call, request, Some(ns))?)?;
            loop {
                match receive(&mut input, &mut buffer)? {
                    Message::Request {
                        request,
                        reload: false,
                    } => {
                        ensure!(
                            request.version == version,
                            "cache routed to an obsolete policy"
                        );
                        send(&mut out, &evaluate(call, request, None)?)?;
                    }
                    next => return Ok(next),
                }
            }
        };
        message = if let Some(code) = &bytecode {
            E::with_bytecode(code, initialize_and_serve)?
        } else {
            let source = E::workload("tenant-cache")
                .replace("__TENANT__", &version.tenant.to_string())
                .replace("__REVISION__", &version.revision.to_string());
            E::with_script(&source, HostApi::Basic, initialize_and_serve)?
        };
    }
}

struct Slot {
    child: Child,
    input: BufWriter<ChildStdin>,
    output: BufReader<ChildStdout>,
    buffer: String,
    policy: Option<(Version, usize)>,
}

impl Slot {
    fn spawn(prepared: Option<&Path>) -> Result<Self> {
        let mut command = Command::new(env::current_exe()?);
        command.arg("tenant-slot");
        if let Some(path) = prepared {
            command.arg("--bytecode").arg(path);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let input = BufWriter::new(child.stdin.take().context("tenant worker stdin")?);
        let output = BufReader::new(child.stdout.take().context("tenant worker stdout")?);
        let mut slot = Self {
            child,
            input,
            output,
            buffer: String::new(),
            policy: None,
        };
        let ready: String = receive(&mut slot.output, &mut slot.buffer)?;
        ensure!(ready == "ready", "unexpected tenant slot status");
        Ok(slot)
    }

    fn invoke(&mut self, request: Request, reload: bool) -> Result<Reply> {
        send(&mut self.input, &Message::Request { request, reload })?;
        receive(&mut self.output, &mut self.buffer)
    }

    fn stop(&mut self) -> Result<()> {
        send(&mut self.input, &Message::Stop)?;
        ensure!(self.child.wait()?.success(), "tenant slot failed to exit");
        Ok(())
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn fixture() -> Vec<Request> {
    let mut revisions = [0; TENANTS];
    (0..256)
        .map(|tick| {
            let updated = tick % 32 == 18;
            let tenant = if updated {
                0
            } else if tick % 7 < 5 {
                tick % 5
            } else {
                5 + (tick * 37) % (TENANTS - 5)
            };
            revisions[tenant] += usize::from(updated);
            Request {
                version: Version {
                    tenant,
                    revision: revisions[tenant],
                },
                payload: [
                    (1 + tick % 7) as i32,
                    (1 + (tick * 7) % 39) as i32,
                    (tick % 5) as i32,
                ],
                updated,
            }
        })
        .collect()
}

pub(super) fn measure<E: Engine>(samples: u32, warmups: u32) -> Result<Vec<Profile>> {
    // Keep the type parameter at the entry point so reports identify the same
    // executable that supplies the worker.
    let source = E::workload("tenant-cache");
    ensure!(
        source.contains("__TENANT__") && source.contains("__REVISION__"),
        "tenant policy template is missing version constants"
    );
    let prepared = E::PREPARED_TENANT_SOURCE
        .map(|source| -> Result<_> {
            let start = Instant::now();
            let bytecode = E::compile_script(source, HostApi::Basic)?;
            let ns = elapsed_ns(start);
            let mut file = tempfile::NamedTempFile::new()?;
            file.write_all(&bytecode)?;
            Ok((file, ns))
        })
        .transpose()?;
    let path = prepared.as_ref().map(|(file, _)| file.path());
    let requests = fixture();
    [8, 32]
        .into_iter()
        .map(|capacity| {
            let mut slots = (0..capacity)
                .map(|_| Slot::spawn(path))
                .collect::<Result<Vec<_>>>()?;
            let mode = if prepared.is_some() {
                "prepared-bytecode-worker-slots"
            } else {
                "source-worker-slots"
            };
            let mut profile = Profile::new(mode, capacity);
            if let Some((_, ns)) = prepared.as_ref() {
                profile.record("shared_template_compile", vec![*ns]);
            }
            profile.counts.insert("possible_tenants", TENANTS as u64);
            let mut hits = Vec::new();
            let mut misses = Vec::new();
            let mut revisions = Vec::new();
            let mut prepared = Vec::new();
            let mut evaluation = Vec::new();
            let mut evictions = 0u64;
            for pass in 0..samples + warmups {
                for slot in &mut slots {
                    slot.policy = None;
                }
                for (tick, &request) in requests.iter().enumerate() {
                    let start = Instant::now();
                    let existing = slots.iter().position(|slot| {
                        slot.policy
                            .is_some_and(|(version, _)| version.tenant == request.version.tenant)
                    });
                    let i = existing.unwrap_or_else(|| {
                        slots
                            .iter()
                            .enumerate()
                            .min_by_key(|(_, slot)| slot.policy.map(|(_, used)| used))
                            .expect("nonempty cache")
                            .0
                    });
                    let slot = &mut slots[i];
                    let reload = slot
                        .policy
                        .is_none_or(|(version, _)| version != request.version);
                    let evicted = existing.is_none() && slot.policy.is_some();
                    let reply = slot.invoke(request, reload)?;
                    slot.policy = Some((request.version, tick));
                    let ns = elapsed_ns(start);
                    ensure!(
                        reply.value == request.expected(),
                        "tenant policy or revision differs from oracle"
                    );
                    ensure!(
                        reply.prepare_ns.is_some() == reload && (!request.updated || reload),
                        "cache skipped required preparation"
                    );
                    if pass < warmups {
                        continue;
                    }
                    evictions += u64::from(evicted);
                    if let Some(load) = reply.prepare_ns {
                        prepared.push(load);
                    }
                    evaluation.push(reply.evaluate_ns);
                    if request.updated {
                        revisions.push(ns);
                    } else if reload {
                        misses.push(ns);
                    } else {
                        hits.push(ns);
                    }
                }
            }
            for slot in &mut slots {
                slot.stop()?;
            }
            ensure!(
                !hits.is_empty() && !misses.is_empty() && !revisions.is_empty(),
                "tenant fixture did not exercise all cache outcomes"
            );
            profile.counts.insert("hits", hits.len() as u64);
            profile.counts.insert("misses", misses.len() as u64);
            profile.counts.insert("updates", revisions.len() as u64);
            profile.counts.insert("evictions", evictions);
            profile.record("hit", hits);
            profile.record("miss", misses);
            profile.record("first_after_revision", revisions);
            profile.record("worker_prepare", prepared);
            profile.record("worker_evaluate", evaluation);
            Ok(profile)
        })
        .collect()
}
