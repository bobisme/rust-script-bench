function run(n, items)
    local acc = 0
    for i = 0, n - 1 do
        acc = acc + host_step(i, i)
    end
    return acc
end
