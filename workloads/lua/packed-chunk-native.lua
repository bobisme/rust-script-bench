function run(n, items)
    local offset = n
    local edits = 0
    for i = 1, #items do
        local index = offset + i - 1
        local tile = items:byte(i)
        if tile >= 250 and index % 7 == 0 then
            host_command(index, tile - 128)
            edits = edits + 1
        end
    end
    return edits
end
