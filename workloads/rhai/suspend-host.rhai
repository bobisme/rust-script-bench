fn run(goal, events) {
    let event = events[0];
    let kind = event[0];
    let id = event[1];
    let value = event[2];
    if kind == 0 { return -(value + 1); }
    if kind == 1 && goal >= 0 { return goal * 17 + value * 3 + id + 1; }
    0
}
