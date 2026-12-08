fn run(n, items) {
    let output = [];
    for row in items {
        let line = row[1];
        if line == "" || line.starts_with("#") { continue; }
        let sep = line.index_of("=");
        if sep <= 0 || sep == line.len - 1 || line.sub_string(0, sep).contains(" ") || line.sub_string(0, sep).contains("\t") {
            output.push([row[0], "0", row[2], "invalid-assignment"]);
        }
    }
    output
}
