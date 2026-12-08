fn run(n, items) {
    let count = 0;
    for item in items {
        let token = item[0];
        host_command(token, host_lookup(token, -10));
        count += 1;
    }
    count
}
