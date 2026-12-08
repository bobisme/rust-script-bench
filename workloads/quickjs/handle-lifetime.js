function run(n, items) {
    for (const [token] of items) host_command(token, host_lookup(token, -10));
    return items.length;
}
