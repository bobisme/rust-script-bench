class Bench {
    static run(n, items) {
        var handler = (n / 2).floor
        var kind = handler % 4 + 1
        for (event in items) {
            if (event[0] == kind) {
                Host.command(event[1], (handler + 1) * 100 + kind * 10 + event[2])
            }
        }
        return n % 2 == 1 ? -1 : 0
    }
}
