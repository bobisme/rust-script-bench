function run(depth, items)
    if depth < 0 then
        local level = -depth - 1
        host_command(level, 200 + level)
        return 0
    end
    host_command(depth, 100 + depth)
    return depth == items[1] and -1 or 0
end
