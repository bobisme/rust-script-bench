class Bench {
    static run(n, items) {
        for (item in items) {
            var token = item[0]
            Host.command(token, Host.lookup(token, -10))
        }
        return items.count
    }
}
