function run(depth, items)
    local failure = items[1]
    host_command(depth, 100 + depth)
    if depth == failure then return -1 end
    if depth > 0 then
        local status = host_reenter(depth - 1, failure)
        if status ~= 0 then return status end
    end
    host_command(depth, 200 + depth)
    return 0
end
