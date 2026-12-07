local function consider(id, distance, available)
    if distance <= 25 and available == 1 then
        host_command(id, 3000 + distance)
        return 1
    end
    return 0
end

function run(n, items)
    local count = 0
    for _, item in ipairs(items) do
        if n == 0 then
            count = count + consider(item[1], item[2], item[3])
        else
            count = count + consider(item, host_lookup(item, 1), host_lookup(item, 2))
        end
    end
    return count
end
