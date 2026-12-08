class Bench {
    static run(depth, items) {
        if (depth < 0) {
            var level = -depth - 1
            Host.command(level, 200 + level)
            return 0
        }
        Host.command(depth, 100 + depth)
        return depth == items[0] ? -1 : 0
    }
}
