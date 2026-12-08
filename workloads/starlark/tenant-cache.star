TENANT = __TENANT__
REVISION = __REVISION__

def run(n, items):
    parcels, weight, zone = items
    excess = max(0, weight - 8 - TENANT % 13)
    return 17 + TENANT * 3 + parcels * (4 + TENANT % 5) + zone * 5 + excess * (3 + REVISION) + REVISION
