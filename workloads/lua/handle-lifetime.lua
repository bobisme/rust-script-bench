function run(n, items)
    for _, item in ipairs(items) do
        local token = item[1]
        host_command(token, host_lookup(token, -10))
    end
    return #items
end
