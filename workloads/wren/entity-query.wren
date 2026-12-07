class Bench {
    static consider(id, distance, available) {
        if (distance <= 25 && available == 1) {
            Host.command(id, 3000 + distance)
            return 1
        }
        return 0
    }

    static run(n, items) {
        var count = 0
        for (item in items) {
            if (n == 0) {
                count = count + consider(item[0], item[1], item[2])
            } else {
                count = count + consider(item, Host.lookup(item, 1), Host.lookup(item, 2))
            }
        }
        return count
    }
}
