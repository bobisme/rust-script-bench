class Bench {
    static run(n, items) {
        var edits = 0
        var index = n
        for (tile in items) {
            if (tile >= 250 && index % 7 == 0) {
                Host.command(index, tile - 128)
                edits = edits + 1
            }
            index = index + 1
        }
        return edits
    }
}
