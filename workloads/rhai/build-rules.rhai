fn run(release, items) {
    let needed = #{};
    needed[items[items.len() - 1][0]] = true;
    for offset in 0..items.len() {
        let row = items[items.len() - offset - 1];
        if needed[row[0]] == true {
            for index in 3..row.len() { needed[row[index]] = true; }
        }
    }
    let actions = [];
    for row in items {
        if needed[row[0]] == true {
            let tool = if release == 1 && row[2] != "" { row[2] } else { row[1] };
            let action = [row[0], tool];
            for index in 3..row.len() { action.push(row[index]); }
            actions.push(action);
        }
    }
    actions
}
