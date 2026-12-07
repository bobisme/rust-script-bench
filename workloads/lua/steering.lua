function run(n, items)
    local velocities = {}
    for i, row in ipairs(items) do
        local dx, dy = row[3] - row[1], row[4] - row[2]
        local ox, oy = row[1] - row[5], row[2] - row[6]
        local attraction = 1.0 / (1.0 + (dx * dx + dy * dy) / 8.0)
        local near = ox * ox + oy * oy
        local avoidance = 0.0
        if near < 9.0 then
            avoidance = (9.0 - near) / (4.0 * (1.0 + near))
        end
        velocities[i] = {dx * attraction + ox * avoidance, dy * attraction + oy * avoidance}
    end
    return velocities
end
