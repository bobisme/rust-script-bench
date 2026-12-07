var Pending = {}

class Bench {
    static run(n, events) {
        var event = events[0]
        var kind = event[0]
        var id = event[1]
        var value = event[2]
        if (kind == 0) {
            var job = Fiber.new {
                var cost = Fiber.yield(-(value + 1))
                return value * 17 + cost * 3 + id + 1
            }
            Pending[id] = job
            return job.call()
        }
        var job = Pending.remove(id)
        if (kind == 1 && job != null) return job.call(value)
        return 0
    }
}
