fn run(n, items) {
    let acc = 0;
    for i in 0..n {
        acc = (acc * 31 + i) % 65521;
    }
    acc
}
