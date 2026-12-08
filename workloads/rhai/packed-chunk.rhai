fn run(n, items) {
    let edits = 0;
    let index = n;
    for tile in items {
        if tile >= 250 && index % 7 == 0 {
            host_command(index, tile - 128);
            edits += 1;
        }
        index += 1;
    }
    edits
}
