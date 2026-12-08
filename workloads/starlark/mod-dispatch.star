def run(n, items):
    handler = n // 2
    kind = handler % 4 + 1
    for tag, worker, value in items:
        if tag == kind:
            host_command(worker, (handler + 1) * 100 + kind * 10 + value)
    return -1 if n % 2 == 1 else 0
