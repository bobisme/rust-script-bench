function run(n, items)
    local counts = {}
    for i = 1, n do counts[i] = 0 end
    for _, item in ipairs(items) do
        local bucket = item % n + 1
        counts[bucket] = counts[bucket] + 1
    end
    local score = 0
    for _, count in ipairs(counts) do
        score = score + count * count
    end
    return score
end
