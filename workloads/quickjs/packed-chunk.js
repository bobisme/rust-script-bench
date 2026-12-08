function run(n, items) {
    const offset = n;
    let edits = 0;
    for (let i = 0; i < items.length; i++) {
        const index = offset + i;
        const tile = items[i];
        if (tile >= 250 && index % 7 === 0) {
            host_command(index, tile - 128);
            edits++;
        }
    }
    return edits;
}
