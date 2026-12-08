class Bench {
    static run(width, items) {
        for (event in items) {
            var device = event[0]
            var time = event[1]
            var token = event[2]
            if (device == -1) {
                Host.command(-1, time)
                for (i in 0...Host.lookup(0, -6)) {
                    var key = Host.lookup(i, -4)
                    var hot = Host.lookup(key, -2) >= 3 ? 1 : 0
                    if (hot == 1 && Host.lookup(key, -3) == 0) {
                        Host.command(key, time)
                    }
                    Host.command(-3 - key, hot)
                }
                Host.command(-2, 0)
            } else if (time > Host.lookup(0, -1) && Host.lookup(device, -100 - token) == 0) {
                Host.command(-3 - device, 2 + time * 65536 + token)
            }
        }
        return Host.lookup(0, -6)
    }
}
