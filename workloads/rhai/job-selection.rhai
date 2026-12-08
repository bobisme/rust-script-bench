fn run(n, items) {
    let selected = 0;
    let best = -1000000;
    for row in items {
        let id = row[0];
        let score = 4 * row[1] - row[2];
        if score > best || (score == best && id < selected) {
            selected = id;
            best = score;
        }
    }
    selected
}
