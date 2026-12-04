class Bench {
    static run(n, items) {
        var acc = 0
        for (i in 0...n) {
            acc = acc + Host.step(i, i)
        }
        return acc
    }
}
