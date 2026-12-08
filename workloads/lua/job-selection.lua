function run(n, items)
    local selected, best = 0, -1000000
    for _, row in ipairs(items) do
        local id, score = row[1], 4 * row[2] - row[3]
        if score > best or (score == best and id < selected) then
            selected, best = id, score
        end
    end
    return selected
end
