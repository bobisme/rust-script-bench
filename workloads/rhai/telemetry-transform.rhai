fn run(n, items) {
    let levels = #{"INFO": "info", "WARN": "warn", "ERR": "error"};
    let services = #{"http-api": "web", "worker-api": "jobs"};
    let output = [];
    for row in items {
        let level = levels[row[1]];
        if level != () {
            let service = services[row[0]] ?? row[0];
            let region = if row.len() == 4 && row[3] != "" { row[3] } else { "unknown" };
            let message = if row[2].starts_with("token=") { "[redacted]" } else { row[2] };
            output.push([service, level, region, message]);
        }
    }
    output
}
