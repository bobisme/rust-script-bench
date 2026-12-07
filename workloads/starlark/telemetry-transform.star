levels = {"INFO": "info", "WARN": "warn", "ERR": "error"}
services = {"http-api": "web", "worker-api": "jobs"}

def run(n, items):
    output = []
    for row in items:
        service, level, message = row[:3]
        if level in levels:
            region = row[3] if len(row) == 4 and row[3] else "unknown"
            if message.startswith("token="):
                message = "[redacted]"
            output.append([services.get(service, service), levels[level], region, message])
    return output
