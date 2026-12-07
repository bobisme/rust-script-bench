function run(n, items) {
    const velocities = [];
    for (const [x, y, tx, ty, bx, by] of items) {
        const dx = tx - x, dy = ty - y;
        const ox = x - bx, oy = y - by;
        const attraction = 1.0 / (1.0 + (dx * dx + dy * dy) / 8.0);
        const near = ox * ox + oy * oy;
        const avoidance = near < 9.0 ? (9.0 - near) / (4.0 * (1.0 + near)) : 0.0;
        velocities.push([dx * attraction + ox * avoidance, dy * attraction + oy * avoidance]);
    }
    return velocities;
}
