fn run(n, items) {
    let request = items[0];
    for i in 1..items.len() {
        let rule = items[i];
        let matches = true;
        for field in 0..4 {
            if rule[field] != "*" && rule[field] != request[field] {
                matches = false;
                break;
            }
        }
        if matches { return [[rule[4], rule[5]]]; }
    }
    [["deny", "default"]]
}
