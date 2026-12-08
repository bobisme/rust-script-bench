function run(n, items)
    local output = {}
    for _, row in ipairs(items) do
        local line = row[2]
        if line ~= "" and line:sub(1, 1) ~= "#" then
            local sep = line:find("=", 1, true)
            if not sep or sep == 1 or sep == #line or line:sub(1, sep - 1):find("[ \t]") then
                output[#output + 1] = {row[1], "0", row[3], "invalid-assignment"}
            end
        end
    end
    return output
end
