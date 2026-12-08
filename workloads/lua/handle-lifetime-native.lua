local held = {}

function run(n, items)
    if n == -1 then
        held = {}
        return 0
    end
    for _, item in ipairs(items) do
        local token = item[1]
        held[#held + 1] = {token, host_make_handle(token)}
    end
    for _, pair in ipairs(held) do
        host_command(pair[1], pair[2]:update())
    end
    return #held
end
