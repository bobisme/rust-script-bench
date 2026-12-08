fn run(width, items) {
    for event in items {
        let device = event[0];
        let time = event[1];
        let token = event[2];
        if device == -1 {
            host_command(-1, time);
            let keys = host_lookup(0, -6);
            for i in 0..keys {
                let key = host_lookup(i, -4);
                let hot = if host_lookup(key, -2) >= 3 { 1 } else { 0 };
                if hot == 1 && host_lookup(key, -3) == 0 {
                    host_command(key, time);
                }
                host_command(-3 - key, hot);
            }
            host_command(-2, 0);
        } else if time > host_lookup(0, -1) && host_lookup(device, -100 - token) == 0 {
            host_command(-3 - device, 2 + time * 65536 + token);
        }
    }
    host_lookup(0, -6)
}
