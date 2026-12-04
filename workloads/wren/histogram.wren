class Bench {
    static run(n, items) {
        var counts = List.filled(n, 0)
        for (item in items) {
            var bucket = item % n
            counts[bucket] = counts[bucket] + 1
        }
        var score = 0
        for (count in counts) {
            score = score + count * count
        }
        return score
    }
}
