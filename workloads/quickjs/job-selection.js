function run(n, items) {
    let selected = 0, best = -1000000;
    for (const [id, priority, travel] of items) {
        const score = 4 * priority - travel;
        if (score > best || (score === best && id < selected)) {
            selected = id;
            best = score;
        }
    }
    return selected;
}
