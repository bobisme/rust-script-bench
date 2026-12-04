function run(n, items)
    local acc = 0
    for i = 0, n - 1 do
        acc = (acc * 31 + i) % 65521
    end
    return acc
end
