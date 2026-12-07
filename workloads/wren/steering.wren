class Bench {
    static run(n, items) {
        var velocities = []
        for (row in items) {
            var dx = row[2] - row[0]
            var dy = row[3] - row[1]
            var ox = row[0] - row[4]
            var oy = row[1] - row[5]
            var attraction = 1.0 / (1.0 + (dx * dx + dy * dy) / 8.0)
            var near = ox * ox + oy * oy
            var avoidance = near < 9.0 ? (9.0 - near) / (4.0 * (1.0 + near)) : 0.0
            velocities.add([dx * attraction + ox * avoidance, dy * attraction + oy * avoidance])
        }
        return velocities
    }
}
