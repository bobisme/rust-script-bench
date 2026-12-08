def run(n, items):
    for item in items:
        token = item[0]
        host_command(token, host_lookup(token, -10))
    return len(items)
