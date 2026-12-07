local levels = {INFO = "info", WARN = "warn", ERR = "error"}
local services = {["http-api"] = "web", ["worker-api"] = "jobs"}

function run(n, items)
    local output = {}
    for _, row in ipairs(items) do
        local level = levels[row[2]]
        if level then
            local service = services[row[1]] or row[1]
            local region = row[4]
            if not region or region == "" then region = "unknown" end
            local message = row[3]
            if string.sub(message, 1, 6) == "token=" then message = "[redacted]" end
            output[#output + 1] = {service, level, region, message}
        end
    end
    return output
end
