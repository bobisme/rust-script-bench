const levels = new Map([["INFO", "info"], ["WARN", "warn"], ["ERR", "error"]]);
const services = new Map([["http-api", "web"], ["worker-api", "jobs"]]);

function run(n, items) {
    const output = [];
    for (const [service, level, message, region] of items) {
        if (levels.has(level)) {
            output.push([
                services.get(service) || service,
                levels.get(level),
                region || "unknown",
                message.startsWith("token=") ? "[redacted]" : message,
            ]);
        }
    }
    return output;
}
