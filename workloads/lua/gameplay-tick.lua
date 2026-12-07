function run(n, items)
    for _, event in ipairs(items) do
        local kind, worker, value = event[1], event[2], event[3]
        local pending = host_lookup(worker, 0)
        local command = 0
        if kind == 1 and pending == 0 then
            command = value
        elseif kind == 2 and pending ~= 0 then
            command = 1000 + value
        elseif kind == 3 and pending == value then
            command = 2000 + value
        -- Begin worker departure
        elseif kind == 4 and pending ~= 0 then
            command = -pending
        -- End worker departure
        end
        if command ~= 0 then
            host_command(worker, command)
        end
    end
    return 0
end
