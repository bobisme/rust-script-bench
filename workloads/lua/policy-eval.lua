function run(n, items)
    local request = items[1]
    for i = 2, #items do
        local rule = items[i]
        local matches = true
        for field = 1, 4 do
            if rule[field] ~= "*" and rule[field] ~= request[field] then
                matches = false
                break
            end
        end
        if matches then return {{rule[5], rule[6]}} end
    end
    return {{"deny", "default"}}
end
