class Bench {
    static run(version, items) {
        if (version == 2) return items
        var upgraded = []
        for (row in items) {
            var priority = row[1] == "0" ? "none" : "normal"
            upgraded.add([row[0], row[1], row[2], priority])
        }
        return upgraded
    }
}
