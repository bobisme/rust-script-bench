class Bench {
    static run(goal, events) {
        var event = events[0]
        var kind = event[0]
        var id = event[1]
        var value = event[2]
        if (kind == 0) return -(value + 1)
        if (kind == 1 && goal >= 0) return goal * 17 + value * 3 + id + 1
        return 0
    }
}
