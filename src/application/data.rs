use super::{Profile, elapsed_ns, event_input, integer, text_input, text_rows};
use crate::{Engine, HostApi, Input, Items, Output, ScriptCall, gameplay};
use anyhow::{Result, ensure};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::Instant,
};

pub(super) fn packed<E: Engine>(samples: u32, warmups: u32) -> Result<Vec<Profile>> {
    let mut profiles = Vec::new();
    for size in [4096, 65_536, 262_144] {
        let bytes: Arc<[u8]> = (0..size)
            .map(|i: usize| ((i * 73 + i / 11 + 17) % 256) as u8)
            .collect();
        let expected: Vec<_> = bytes
            .iter()
            .copied()
            .enumerate()
            .filter(|(offset, tile)| *tile >= 250 && offset % 7 == 0)
            .map(|(offset, tile)| (offset as i32, i32::from(tile) - 128))
            .collect();
        let mut modes = vec![(
            "expanded-integers",
            Items::Integers(bytes.iter().copied().map(i32::from).collect()),
            size * std::mem::size_of::<i32>(),
        )];
        if E::NATIVE_PACKED_SOURCE.is_some() {
            modes.extend([
                (
                    "copied-buffer",
                    Items::Bytes {
                        data: Arc::clone(&bytes),
                        borrowed: false,
                    },
                    size,
                ),
                (
                    "host-buffer",
                    Items::Bytes {
                        data: Arc::clone(&bytes),
                        borrowed: true,
                    },
                    0,
                ),
            ]);
        }
        for (mode, items, copied) in modes {
            // Portable engines with limited list heaps receive pages. The same
            // page boundaries are used for every representation and adapter.
            let pages = (0..size)
                .step_by(4096)
                .map(|offset| {
                    let page = match &items {
                        Items::Integers(data) => {
                            Items::Integers(data[offset..offset + 4096].to_vec())
                        }
                        Items::Bytes { borrowed, .. } => Items::Bytes {
                            data: Arc::from(&bytes[offset..offset + 4096]),
                            borrowed: *borrowed,
                        },
                        _ => unreachable!(),
                    };
                    Input {
                        n: offset as i32,
                        items: page,
                    }
                })
                .collect::<Vec<_>>();
            let mut times = Vec::new();
            let source = if matches!(items, Items::Integers(_)) {
                E::workload("packed-chunk")
            } else {
                E::NATIVE_PACKED_SOURCE.expect("native buffer source")
            };
            E::with_script(source, HostApi::Gameplay, |call| {
                for index in 0..warmups + samples {
                    gameplay::reset_command_trace(expected.len());
                    let start = Instant::now();
                    let mut count = 0;
                    for page in &pages {
                        count += integer(call(page)?)?;
                    }
                    let ns = elapsed_ns(start);
                    ensure!(count as usize == expected.len(), "wrong packed edit count");
                    gameplay::check_commands(&expected)?;
                    if index >= warmups {
                        times.push(ns);
                    }
                }
                Ok(())
            })?;
            let mut profile = Profile::new(mode, size);
            profile.counts.insert("bytes_marshaled", copied as u64);
            profile
                .counts
                .insert("edits_per_chunk", expected.len() as u64);
            profile.rates.insert(
                "input_bytes_per_second",
                size as f64 * times.len() as f64 * 1e9 / times.iter().sum::<f64>(),
            );
            profile.record("chunk", times);
            profiles.push(profile);
        }
    }
    if E::NATIVE_PACKED_SOURCE.is_none() {
        profiles.extend([
            Profile::unsupported("copied-buffer", "no byte-buffer binding"),
            Profile::unsupported("host-buffer", "no read-only host-buffer binding"),
        ]);
    }
    Ok(profiles)
}

struct Rule {
    fields: Vec<String>,
}

fn allows_match(selectors: &[String], request: &[String]) -> bool {
    selectors
        .iter()
        .zip(request)
        .all(|(selector, key)| selector == "*" || selector == key)
}

pub(super) fn policy<E: Engine>(samples: u32, warmups: u32) -> Result<Vec<Profile>> {
    let mut profiles = Vec::new();
    for size in [128, 1024, 4096] {
        let rules: Vec<_> = (0..size)
            .map(|i| Rule {
                fields: vec![
                    if i % 29 == 0 {
                        "*".into()
                    } else {
                        format!("action{}", (i * 7 + i / 13) % 9)
                    },
                    if i % 233 == 0 && i > 0 {
                        "*".into()
                    } else {
                        format!("resource{}", (i * 13 + i / 7) % 97)
                    },
                    if i % 17 == 0 {
                        "*".into()
                    } else {
                        format!("role{}", (i * 11 + i / 3) % 11)
                    },
                    if i % 5 == 0 {
                        "*".into()
                    } else {
                        format!("tenant{}", (i * 3 + i / 4) % 7)
                    },
                    if i % 3 == 0 { "deny" } else { "allow" }.into(),
                    i.to_string(),
                ],
            })
            .collect();
        let index = rules.iter().enumerate().fold(
            HashMap::<_, Vec<usize>>::new(),
            |mut buckets, (i, rule)| {
                buckets
                    .entry((rule.fields[0].as_str(), rule.fields[1].as_str()))
                    .or_default()
                    .push(i);
                buckets
            },
        );
        let requests: Vec<_> = (0..32)
            .map(|i| {
                if i % 4 == 0 {
                    let rule = &rules[(size - 1 - i * 3) % size].fields;
                    return rule[..4]
                        .iter()
                        .map(|field| {
                            if field == "*" {
                                "standard".to_owned()
                            } else {
                                field.clone()
                            }
                        })
                        .collect::<Vec<_>>();
                }
                ([
                    format!("action{}", i % 11),
                    format!("resource{}", (i * 17) % 113),
                    format!("role{}", i % 11),
                    format!("tenant{}", i % 7),
                ])
                .to_vec()
            })
            .collect();
        let expected: Vec<_> = requests
            .iter()
            .map(|request| {
                Output::TextRows(vec![
                    rules
                        .iter()
                        .find(|rule| allows_match(&rule.fields[..4], request))
                        .map_or_else(
                            || vec!["deny".into(), "default".into()],
                            |rule| rule.fields[4..].to_vec(),
                        ),
                ])
            })
            .collect();
        let scan = (0..rules.len()).collect::<Vec<_>>();
        for (mode, indexed) in [("full-scan", false), ("indexed", true)] {
            let mut times = Vec::new();
            let mut candidates = 0u64;
            E::with_script(E::workload("policy-eval"), HostApi::Basic, |call| {
                for iteration in 0..warmups + samples {
                    for (request, want) in requests.iter().zip(&expected) {
                        let start = Instant::now();
                        let mut positions = Vec::new();
                        let request_candidates = if indexed {
                            for method in [request[0].as_str(), "*"] {
                                for resource in [request[1].as_str(), "*"] {
                                    positions.extend(
                                        index
                                            .get(&(method, resource))
                                            .into_iter()
                                            .flatten()
                                            .copied(),
                                    );
                                }
                            }
                            positions.sort_unstable();
                            positions.as_slice()
                        } else {
                            scan.as_slice()
                        };
                        let default = Output::TextRows(vec![vec!["deny".into(), "default".into()]]);
                        let mut actual = default;
                        let mut delivered = 0;
                        // Preserve global priority across pages while keeping the
                        // entire working set within the smallest adapter's heap.
                        for page in request_candidates.chunks(256) {
                            let rows = std::iter::once(request.clone())
                                .chain(page.iter().map(|&index| rules[index].fields.clone()))
                                .collect();
                            actual = call(&text_input(rows))?;
                            delivered += page.len() as u64;
                            let Output::TextRows(result) = &actual else {
                                anyhow::bail!("expected one policy decision")
                            };
                            ensure!(
                                result.len() == 1 && result[0].len() == 2,
                                "expected decision and rule"
                            );
                            if result[0][1] != "default" {
                                break;
                            }
                            ensure!(result[0][0] == "deny", "default decision must deny");
                        }
                        let ns = elapsed_ns(start);
                        ensure!(
                            &actual == want,
                            "policy decision or winning rule differs for {request:?}"
                        );
                        if iteration >= warmups {
                            times.push(ns);
                            candidates += delivered;
                        }
                    }
                }
                Ok(())
            })?;
            let mut profile = Profile::new(mode, size);
            profile.counts.insert("requests", times.len() as u64);
            profile.counts.insert("candidate_rules", candidates);
            profile.record("decision", times);
            profiles.push(profile);
        }
    }
    Ok(profiles)
}

fn line_row(index: usize, line: &str) -> Vec<String> {
    vec![index.to_string(), line.into(), line.len().to_string()]
}

fn diagnostic(index: usize, line: &str) -> Option<Vec<String>> {
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let valid = line.split_once('=').is_some_and(|(key, value)| {
        !key.is_empty() && !key.contains([' ', '\t']) && !value.is_empty()
    });
    (!valid).then(|| {
        vec![
            index.to_string(),
            "0".into(),
            line.len().to_string(),
            "invalid-assignment".into(),
        ]
    })
}

pub(super) fn diagnostics<E: Engine>(samples: u32, warmups: u32) -> Result<Vec<Profile>> {
    let mut profiles = Vec::new();
    for size in [128, 1024] {
        let initial = (0..size)
            .map(|i| format!("setting{i}=värde"))
            .collect::<Vec<_>>();
        let edits: Vec<Vec<_>> = (0..16)
            .map(|step| {
                [
                    step * 7 % size,
                    (step * 7 + 1) % size,
                    ((step + 15) % 16 * 7 + 1) % size,
                ]
                .into_iter()
                .zip(["setting=東京", "clé broken", "setting=restored"])
                .map(|(index, line)| (index, line.to_owned()))
                .collect()
            })
            .collect();
        let mut edits = edits;
        edits[4][0].1 = "=empty-key".into();
        edits[7][0].1 = "empty-value=".into();
        edits[9][0].1 = "# commentaire".into();
        edits[12][0].1 = "tab\tkey=value".into();
        edits[13][0].1 = "clé=".into();
        edits[14][0].1 = String::new();
        let mut snapshot = initial.clone();
        let mut want = Vec::new();
        for batch in &edits {
            for (index, line) in batch {
                snapshot[*index].clone_from(line);
            }
            want.push(
                snapshot
                    .iter()
                    .enumerate()
                    .filter_map(|(index, line)| diagnostic(index, line))
                    .collect::<Vec<_>>(),
            );
        }
        for (mode, incremental) in [("whole-document", false), ("dirty-lines", true)] {
            let mut times = Vec::new();
            E::with_script(E::workload("text-diagnostics"), HostApi::Basic, |call| {
                for pass in 0..warmups + samples {
                    let mut content = initial.clone();
                    let mut live = BTreeMap::new();
                    for (batch, want) in edits.iter().zip(&want) {
                        let start = Instant::now();
                        for (index, line) in batch {
                            content[*index].clone_from(line);
                            live.remove(index);
                        }
                        let rows = if incremental {
                            batch
                                .iter()
                                .map(|(index, line)| line_row(*index, line))
                                .collect()
                        } else {
                            live.clear();
                            content
                                .iter()
                                .enumerate()
                                .map(|(index, line)| line_row(index, line))
                                .collect()
                        };
                        for row in text_rows(call(&text_input(rows))?)? {
                            ensure!(row.len() == 4, "invalid diagnostic shape");
                            live.insert(row[0].parse::<usize>()?, row);
                        }
                        let ns = elapsed_ns(start);
                        ensure!(
                            live.values().eq(want.iter()),
                            "diagnostic ranges differ from oracle"
                        );
                        if pass >= warmups {
                            times.push(ns);
                        }
                    }
                }
                Ok(())
            })?;
            let mut profile = Profile::new(mode, size);
            profile.counts.insert("edits", (times.len() * 3) as u64);
            profile.record("edit_batch", times);
            profiles.push(profile);
        }
    }
    Ok(profiles)
}

struct JobTrace {
    people: usize,
    candidates: Vec<Vec<[i32; 3]>>,
}

impl JobTrace {
    const TICKS: usize = 24;

    fn new(people: usize) -> Self {
        let candidates = (0..Self::TICKS * people)
            .map(|turn| {
                let tick = turn / people;
                let person = turn % people;
                (0..12)
                    .map(|slot| {
                        let id = (person * 3 + slot * 7 + tick / 4) % (people * 2);
                        let urgency = (id * 17 + tick * 3) % 19;
                        let travel = (id.abs_diff(person) + slot) % 23;
                        [id as i32 + 1, urgency as i32, travel as i32]
                    })
                    .collect()
            })
            .collect();
        Self { people, candidates }
    }

    fn replay(
        &self,
        mut choose: impl FnMut(Vec<[i32; 3]>) -> Result<i32>,
    ) -> Result<(Vec<i32>, Vec<f64>, usize)> {
        let mut available_at = vec![0; self.people * 2 + 1];
        let mut cool_until = vec![0; self.people];
        let mut decisions = Vec::new();
        let mut times = Vec::new();
        let mut inspected = 0;
        for (tick, rows) in self.candidates.chunks_exact(self.people).enumerate() {
            let start = Instant::now();
            for (person, candidates) in rows.iter().enumerate() {
                if cool_until[person] > tick {
                    decisions.push(0);
                    continue;
                }
                let rows: Vec<_> = candidates
                    .iter()
                    .copied()
                    .filter(|[id, _, _]| available_at[*id as usize] <= tick)
                    .collect();
                inspected += rows.len();
                let selected = choose(rows)?;
                if selected != 0 {
                    ensure!(
                        candidates.iter().any(|row| row[0] == selected)
                            && available_at[selected as usize] <= tick,
                        "selected a job outside this worker's available candidates"
                    );
                    available_at[selected as usize] = tick + 2 + selected as usize % 5;
                    cool_until[person] = tick + 1 + selected as usize % 3;
                }
                decisions.push(selected);
            }
            times.push(elapsed_ns(start));
        }
        Ok((decisions, times, inspected))
    }
}

pub(super) fn jobs<E: Engine>(samples: u32, warmups: u32) -> Result<Vec<Profile>> {
    [32, 256]
        .into_iter()
        .map(|people| {
            let trace = JobTrace::new(people);
            let (want, _, _) = trace.replay(|rows| {
                Ok(rows
                    .iter()
                    .max_by_key(|[id, priority, cost]| (priority * 4 - cost, -id))
                    .map_or(0, |row| row[0]))
            })?;
            let mut times = Vec::new();
            let mut considered = 0;
            E::with_script(
                E::workload("job-selection"),
                HostApi::Basic,
                |call: &mut ScriptCall<'_>| {
                    for pass in 0..samples + warmups {
                        let (actual, timings, inspected) =
                            trace.replay(|rows| integer(call(&event_input(0, rows))?))?;
                        ensure!(
                            actual == want,
                            "job choices differ from the ordered Rust reference"
                        );
                        if pass >= warmups {
                            times.extend(timings);
                            considered += inspected;
                        }
                    }
                    Ok(())
                },
            )?;
            let mut profile = Profile::new("resident-policy", people);
            profile.counts.insert("candidate_jobs", considered as u64);
            profile.counts.insert(
                "assignments",
                want.iter().filter(|&&id| id != 0).count() as u64 * u64::from(samples),
            );
            profile.record("tick", times);
            Ok(profile)
        })
        .collect()
}
