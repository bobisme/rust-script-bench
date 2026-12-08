function run(width, items) {
    for (const [device, time, token] of items) {
        if (device === -1) {
            host_command(-1, time);
            const keys = host_lookup(0, -6);
            for (let i = 0; i < keys; i++) {
                const key = host_lookup(i, -4);
                const hot = host_lookup(key, -2) >= 3 ? 1 : 0;
                if (hot && !host_lookup(key, -3)) host_command(key, time);
                host_command(-3 - key, hot);
            }
            host_command(-2, 0);
        } else if (time > host_lookup(0, -1) && host_lookup(device, -100 - token) === 0) {
            host_command(-3 - device, 2 + time * 65536 + token);
        }
    }
    return host_lookup(0, -6);
}
