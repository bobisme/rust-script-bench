fn run(version, items) {
    if version == 2 { return items; }
    let upgraded = [];
    for row in items {
        let priority = if row[1] == "0" { "none" } else { "normal" };
        upgraded.push([row[0], row[1], row[2], priority]);
    }
    upgraded
}
