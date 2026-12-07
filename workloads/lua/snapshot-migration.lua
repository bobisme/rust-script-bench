function run(version, items)
    if version == 2 then return items end
    local upgraded = {}
    for _, row in ipairs(items) do
        local priority = row[2] == "0" and "none" or "normal"
        upgraded[#upgraded + 1] = {row[1], row[2], row[3], priority}
    end
    return upgraded
end
