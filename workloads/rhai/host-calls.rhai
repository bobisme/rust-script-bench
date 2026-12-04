fn run(n, items) {
    let acc = 0;
    for i in 0..n {
        acc += host_step(i, i);
    }
    acc
}
