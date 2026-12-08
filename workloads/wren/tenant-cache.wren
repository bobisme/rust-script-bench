class Bench {
    static run(n, items) {
        var tenant = __TENANT__
        var revision = __REVISION__
        var extra = items[1] - 8 - tenant % 13
        var excess = extra > 0 ? extra : 0
        return 17 + tenant * 3 + items[0] * (4 + tenant % 5) + items[2] * 5 + excess * (3 + revision) + revision
    }
}
