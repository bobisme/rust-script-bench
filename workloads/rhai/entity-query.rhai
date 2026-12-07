fn consider(id, distance, available) {
    if distance <= 25 && available == 1 {
        host_command(id, 3000 + distance);
        return 1;
    }
    0
}

fn run(n, items) {
    let count = 0;
    for item in items {
        if n == 0 {
            count += consider(item[0], item[1], item[2]);
        } else {
            count += consider(item, host_lookup(item, 1), host_lookup(item, 2));
        }
    }
    count
}
