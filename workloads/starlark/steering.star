def run(n, items):
    velocities = []
    for x, y, tx, ty, bx, by in items:
        dx, dy = tx - x, ty - y
        ox, oy = x - bx, y - by
        attraction = 1.0 / (1.0 + (dx * dx + dy * dy) / 8.0)
        near = ox * ox + oy * oy
        avoidance = (9.0 - near) / (4.0 * (1.0 + near)) if near < 9.0 else 0.0
        velocities.append([dx * attraction + ox * avoidance, dy * attraction + oy * avoidance])
    return velocities
