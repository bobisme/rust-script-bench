class Bench {
    static run(n, items) {
        var request = items[0]
        for (i in 1...items.count) {
            var rule = items[i]
            var matches = true
            for (field in 0...4) {
                if (rule[field] != "*" && rule[field] != request[field]) {
                    matches = false
                    break
                }
            }
            if (matches) return [[rule[4], rule[5]]]
        }
        return [["deny", "default"]]
    }
}
