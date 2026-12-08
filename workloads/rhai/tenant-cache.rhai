fn run(n, items) {
    let tenant = __TENANT__;
    let revision = __REVISION__;
    let excess = max(0, items[1] - 8 - tenant % 13);
    17 + tenant * 3 + items[0] * (4 + tenant % 5) + items[2] * 5 + excess * (3 + revision) + revision
}
