def run(width, items):
    for device, time, token in items:
        if device == -1:
            host_command(-1, time)
            for i in range(host_lookup(0, -6)):
                key = host_lookup(i, -4)
                hot = 1 if host_lookup(key, -2) >= 3 else 0
                if hot == 1 and host_lookup(key, -3) == 0:
                    host_command(key, time)
                host_command(-3 - key, hot)
            host_command(-2, 0)
        elif time > host_lookup(0, -1) and host_lookup(device, -100 - token) == 0:
            host_command(-3 - device, 2 + time * 65536 + token)
    return host_lookup(0, -6)
