function run(n, items) {
    const counts = Array(n).fill(0);
    for (const item of items) {
        counts[item % n]++;
    }
    let score = 0;
    for (const count of counts) {
        score += count * count;
    }
    return score;
}
