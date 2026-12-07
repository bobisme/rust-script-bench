function run(release, items)
    local needed = {[items[#items][1]] = true}
    for i = #items, 1, -1 do
        local row = items[i]
        if needed[row[1]] then
            for d = 4, #row do needed[row[d]] = true end
        end
    end
    local actions = {}
    for _, row in ipairs(items) do
        if needed[row[1]] then
            local tool = row[2]
            if release == 1 and row[3] ~= "" then tool = row[3] end
            local action = {row[1], tool}
            for d = 4, #row do action[#action + 1] = row[d] end
            actions[#actions + 1] = action
        end
    end
    return actions
end
