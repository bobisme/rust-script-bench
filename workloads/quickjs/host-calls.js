function run(n, items) {
    let acc = 0;
    for (let i = 0; i < n; i++) {
        acc += host_step(i, i);
    }
    return acc;
}
