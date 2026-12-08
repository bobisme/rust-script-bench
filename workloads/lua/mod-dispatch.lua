function run(n, items)
    local handler = math.floor(n / 2)
    local kind = handler % 4 + 1
    for _, event in ipairs(items) do
        if event[1] == kind then
            host_command(event[2], (handler + 1) * 100 + kind * 10 + event[3])
        end
    end
    return n % 2 == 1 and -1 or 0
end
