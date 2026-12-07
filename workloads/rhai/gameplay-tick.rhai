fn run(n, items) {
    for event in items {
        let kind = event[0];
        let worker = event[1];
        let value = event[2];
        let pending = host_lookup(worker, 0);
        let command = 0;
        if kind == 1 && pending == 0 {
            command = value;
        } else if kind == 2 && pending != 0 {
            command = 1000 + value;
        } else if kind == 3 && pending == value {
            command = 2000 + value;
        }
        // Begin worker departure
        else if kind == 4 && pending != 0 {
            command = -pending;
        }
        // End worker departure
        if command != 0 {
            host_command(worker, command);
        }
    }
    0
}
