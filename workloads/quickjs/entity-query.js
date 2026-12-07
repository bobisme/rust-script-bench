function consider(id, distance, available) {
    if (distance <= 25 && available === 1) {
        host_command(id, 3000 + distance);
        return 1;
    }
    return 0;
}

function run(n, items) {
    let count = 0;
    for (const item of items) {
        if (n === 0) count += consider(...item);
        else count += consider(item, host_lookup(item, 1), host_lookup(item, 2));
    }
    return count;
}
