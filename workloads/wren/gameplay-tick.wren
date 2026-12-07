class Bench {
    static run(n, items) {
        for (event in items) {
            var kind = event[0]
            var worker = event[1]
            var value = event[2]
            var pending = Host.lookup(worker, 0)
            var command = 0
            if (kind == 1 && pending == 0) {
                command = value
            } else if (kind == 2 && pending != 0) {
                command = 1000 + value
            } else if (kind == 3 && pending == value) {
                command = 2000 + value
            }
            // Begin worker departure
            if (kind == 4 && pending != 0) {
                command = -pending
            }
            // End worker departure
            if (command != 0) Host.command(worker, command)
        }
        return 0
    }
}
