function run(n, items) {
    let acc = 0;
    for (let i = 0; i < n; i++) {
        acc = (acc * 31 + i) % 65521;
    }
    return acc;
}
