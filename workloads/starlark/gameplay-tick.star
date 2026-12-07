def run(n, items):
    for kind, worker, value in items:
        pending = host_lookup(worker, 0)
        command = 0
        if kind == 1 and pending == 0:
            command = value
        elif kind == 2 and pending != 0:
            command = 1000 + value
        elif kind == 3 and pending == value:
            command = 2000 + value
        # Begin worker departure
        elif kind == 4 and pending != 0:
            command = -pending
        # End worker departure
        if command != 0:
            host_command(worker, command)
    return 0
