function run(width, items)
    for _, event in ipairs(items) do
        local device, time, token = event[1], event[2], event[3]
        if device == -1 then
            host_command(-1, time)
            for i = 0, host_lookup(0, -6) - 1 do
                local key = host_lookup(i, -4)
                local hot = host_lookup(key, -2) >= 3 and 1 or 0
                if hot == 1 and host_lookup(key, -3) == 0 then
                    host_command(key, time)
                end
                host_command(-3 - key, hot)
            end
            host_command(-2, 0)
        elseif time > host_lookup(0, -1) and host_lookup(device, -100 - token) == 0 then
            host_command(-3 - device, 2 + time * 65536 + token)
        end
    end
    return host_lookup(0, -6)
end
