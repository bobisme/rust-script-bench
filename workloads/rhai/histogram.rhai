fn run(n, items) {
    let counts = [];
    for i in 0..n {
        counts.push(0);
    }
    for item in items {
        let bucket = item % n;
        counts[bucket] += 1;
    }
    let score = 0;
    for count in counts {
        score += count * count;
    }
    score
}
