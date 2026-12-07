use crate::{HostAction, HostApi, Input, Items, Output, agent::transfer_expected};

pub(crate) struct Case {
    pub profile: Option<&'static str>,
    pub input: Input,
    pub expected: Output,
    pub host: HostApi,
    pub batch: u32,
    pub steps: u32,
    pub expected_calls: Option<Vec<(HostAction, i32, i32)>>,
}

pub(crate) fn ledger() -> Vec<Case> {
    [("small", 12), ("burst", 100)]
        .into_iter()
        .map(|(profile, count)| {
            // Fixed prelude reaches skip, reject, and approve before the seeded tail.
            let mut events = vec![[1, 1, 1], [1, 2, 3], [1, 3, 3], [2, 3, 4], [4, 1, 11]];
            let mut state = 0xb37e_91d2u32;
            let mut pick = |bound| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((state >> 16) % bound) as i32
            };
            events.extend((events.len()..count).map(|_| [1 + pick(8), 1 + pick(8), pick(10) - 1]));
            let (expected, calls) = transfer_expected(8, &events);
            Case {
                profile: Some(profile),
                input: Input {
                    n: 8,
                    items: Items::Events(events),
                },
                expected: Output::Integer(expected),
                host: HostApi::Ledger,
                batch: 8,
                steps: count as u32,
                expected_calls: Some(calls),
            }
        })
        .collect()
}

pub(crate) fn telemetry() -> Case {
    telemetry_rows(128)
}

pub(crate) fn telemetry_rows(count: usize) -> Case {
    let rows: Vec<Vec<String>> = (0..count)
        .map(|i| {
            let service = ["http-api", "worker-api", "indexer", "web"][i % 4];
            let level = ["INFO", "WARN", "DEBUG", "ERR", "TRACE"][i / 3 % 5];
            let message = match i % 7 {
                0 => "token=fixture-canary",
                1 => "",
                2 => "file \"résumé\" stored at C:\\jobs",
                3 => "database timeout\nwill retry",
                4 => "sync complete",
                5 => "token",
                _ => "upstream returned 429",
            };
            let mut row = vec![service.into(), level.into(), message.into()];
            if i % 5 != 0 {
                row.push(["us-east", "eu-west", "", "ap-south"][i / 2 % 4].into());
            }
            row
        })
        .collect();
    telemetry_case(rows)
}

pub(crate) fn telemetry_case(rows: Vec<Vec<String>>) -> Case {
    let count = rows.len();
    let expected = rows
        .iter()
        .filter_map(|row| {
            let service = match row[0].as_str() {
                "http-api" => "web",
                "worker-api" => "jobs",
                name => name,
            };
            let level = match row[1].as_str() {
                "INFO" => "info",
                "WARN" => "warn",
                "ERR" => "error",
                _ => return None,
            };
            let message = if row[2].starts_with("token=") {
                "[redacted]"
            } else {
                &row[2]
            };
            let region = row
                .get(3)
                .filter(|value| !value.is_empty())
                .map_or("unknown", String::as_str);
            Some([service, level, region, message].map(str::to_owned).into())
        })
        .collect();
    Case {
        profile: None,
        input: Input {
            n: 0,
            items: Items::TextRows(rows),
        },
        expected: Output::TextRows(expected),
        host: HostApi::Basic,
        batch: 8,
        steps: count as u32,
        expected_calls: None,
    }
}

pub(crate) fn steering() -> Case {
    let mut seed = 0x61a7_9b65u32;
    let mut offset = |scale| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        f64::from((seed >> 8) % 2048) / 1024.0 * scale - scale
    };
    let rows: Vec<_> = (0..512)
        .map(|i| {
            let x = offset(128.0);
            let y = offset(128.0);
            let (dx, dy) = if i % 17 == 0 {
                (0.0, 0.0)
            } else {
                (offset(8.0), offset(8.0))
            };
            let (ox, oy) = match i % 13 {
                0 => (0.0, 0.0),
                1 => (3.0, 0.0),
                _ => (offset(4.0), offset(4.0)),
            };
            [x, y, x + dx, y + dy, x + ox, y + oy]
        })
        .collect();
    let expected = rows
        .iter()
        .map(|&[x, y, tx, ty, ox, oy]| {
            let [toward_target, from_obstacle] = [[tx - x, ty - y], [x - ox, y - oy]];
            let distance_squared = |[x, y]: [f64; 2]| x * x + y * y;
            let attraction = (1.0 + distance_squared(toward_target) / 8.0).recip();
            let near = distance_squared(from_obstacle);
            let avoidance = (9.0 - near).max(0.0) / (4.0 * (1.0 + near));
            std::array::from_fn(|axis| {
                toward_target[axis] * attraction + from_obstacle[axis] * avoidance
            })
        })
        .collect();
    Case {
        profile: None,
        steps: rows.len() as u32,
        input: Input {
            n: 0,
            items: Items::FloatRows(rows),
        },
        expected: Output::FloatRows(expected),
        host: HostApi::Basic,
        batch: 8,
        expected_calls: None,
    }
}

pub(crate) fn build_rules() -> Vec<Case> {
    use std::collections::{BTreeSet, HashMap};

    let mut rows: Vec<Vec<String>> = (0..96)
        .map(|i| {
            let mut row = vec![
                format!("obj-{i:02}"),
                ["copy", "compile", "link"][i % 3].into(),
                if i % 7 == 0 {
                    "optimize".into()
                } else {
                    String::new()
                },
            ];
            if i >= 12 {
                // Many targets share these prerequisites. Some targets remain unreachable.
                row.push(format!("obj-{:02}", i - 12));
                row.push(format!("obj-{:02}", i % 5));
            }
            row
        })
        .collect();
    rows.push(
        [
            "package",
            "assemble",
            "assemble-release",
            "obj-93",
            "obj-94",
            "obj-71",
            "obj-93",
        ]
        .map(str::to_owned)
        .into(),
    );

    // Walk down from the requested target. File order is the canonical order
    // of actions, with dependencies listed before their consumers.
    let indices: HashMap<_, _> = rows
        .iter()
        .enumerate()
        .map(|(i, row)| (row[0].as_str(), i))
        .collect();
    let mut pending = vec![rows.len() - 1];
    let mut needed = BTreeSet::new();
    while let Some(i) = pending.pop() {
        if needed.insert(i) {
            pending.extend(rows[i][3..].iter().map(|dep| indices[dep.as_str()]));
        }
    }

    [("debug", 0), ("release", 1)]
        .into_iter()
        .map(|(profile, release)| {
            let expected = needed
                .iter()
                .map(|&i| {
                    let row = &rows[i];
                    let tool = if release == 1 && !row[2].is_empty() {
                        &row[2]
                    } else {
                        &row[1]
                    };
                    let mut action = vec![row[0].clone(), tool.clone()];
                    action.extend_from_slice(&row[3..]);
                    action
                })
                .collect();
            Case {
                profile: Some(profile),
                input: Input {
                    n: release,
                    items: Items::TextRows(rows.clone()),
                },
                expected: Output::TextRows(expected),
                host: HostApi::Basic,
                batch: 8,
                steps: rows.len() as u32,
                expected_calls: None,
            }
        })
        .collect()
}

pub(crate) fn migration_case(version: i32, rows: Vec<Vec<String>>) -> (Input, Output) {
    let mut result = rows.clone();
    if version == 1 {
        for row in &mut result {
            let priority = if row[1] == "0" { "none" } else { "normal" };
            row.push(priority.into());
        }
    }
    (
        Input {
            n: version,
            items: Items::TextRows(rows),
        },
        Output::TextRows(result),
    )
}

pub(crate) fn migration_cases(public: bool) -> Vec<(Input, Output)> {
    let legacy = |worker: &str, pending: &str, stock: &str| {
        [worker, pending, stock].map(str::to_owned).into()
    };
    let current = |worker: &str, pending: &str, stock: &str, priority: &str| {
        [worker, pending, stock, priority].map(str::to_owned).into()
    };
    if public {
        return vec![
            migration_case(1, vec![legacy("0", "7", "5")]),
            migration_case(1, vec![legacy("4", "0", "2"), legacy("0", "99", "0")]),
            migration_case(
                2,
                vec![
                    current("5", "3", "39", "urgent"),
                    current("2", "0", "7", "none"),
                ],
            ),
            migration_case(1, vec![]),
        ];
    }
    let mut cases = vec![
        migration_case(1, vec![legacy("0", "0", "99")]),
        migration_case(2, vec![]),
        migration_case(2, vec![current("9", "99", "10", "urgent")]),
    ];
    for i in 0..24 {
        let version = if i % 4 == 0 { 2 } else { 1 };
        let rows = (0..(i % 9 + 1))
            .rev()
            .map(|j| {
                let job = if j % 4 == 0 {
                    0
                } else {
                    (i * 13 + j * 11) % 99 + 1
                };
                let worker = (j * 3 + i).to_string();
                let stock = ((j * 17 + i * 7) % 100).to_string();
                if version == 2 {
                    current(
                        &worker,
                        &job.to_string(),
                        &stock,
                        if job == 0 { "none" } else { "urgent" },
                    )
                } else {
                    legacy(&worker, &job.to_string(), &stock)
                }
            })
            .collect();
        cases.push(migration_case(version, rows));
    }
    cases
}
