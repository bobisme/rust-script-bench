class Bench {
    static run(n, items) {
        var selected = 0
        var best = -1000000
        for (row in items) {
            var id = row[0]
            var score = 4 * row[1] - row[2]
            if (score > best || (score == best && id < selected)) {
                selected = id
                best = score
            }
        }
        return selected
    }
}
