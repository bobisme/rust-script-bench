fn run(n, items) {
    let velocities = [];
    for row in items {
        let dx = row[2] - row[0];
        let dy = row[3] - row[1];
        let ox = row[0] - row[4];
        let oy = row[1] - row[5];
        let attraction = 1.0 / (1.0 + (dx * dx + dy * dy) / 8.0);
        let near = ox * ox + oy * oy;
        let avoidance = if near < 9.0 { (9.0 - near) / (4.0 * (1.0 + near)) } else { 0.0 };
        velocities.push([dx * attraction + ox * avoidance, dy * attraction + oy * avoidance]);
    }
    velocities
}
