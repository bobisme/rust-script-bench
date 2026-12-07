class Bench {
    static run(release, items) {
        var needed = {}
        needed[items[-1][0]] = true
        for (i in (items.count - 1)..0) {
            var row = items[i]
            if (needed.containsKey(row[0]) && row.count > 3) {
                for (d in 3...row.count) needed[row[d]] = true
            }
        }
        var actions = []
        for (row in items) {
            if (needed.containsKey(row[0])) {
                var tool = release == 1 && row[2] != "" ? row[2] : row[1]
                var action = [row[0], tool]
                if (row.count > 3) {
                    for (d in 3...row.count) action.add(row[d])
                }
                actions.add(action)
            }
        }
        return actions
    }
}
