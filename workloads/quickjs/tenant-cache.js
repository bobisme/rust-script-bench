const tenant = __TENANT__;
const revision = __REVISION__;

function run(n, [parcels, weight, zone]) {
    const excess = Math.max(0, weight - 8 - tenant % 13);
    return 17 + tenant * 3 + parcels * (4 + tenant % 5) + zone * 5 + excess * (3 + revision) + revision;
}
