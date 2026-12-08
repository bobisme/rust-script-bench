local tenant, revision = __TENANT__, __REVISION__

function run(n, items)
    local parcels, weight, zone = items[1], items[2], items[3]
    local excess = math.max(0, weight - 8 - tenant % 13)
    return 17 + tenant * 3 + parcels * (4 + tenant % 5) + zone * 5 + excess * (3 + revision) + revision
end
