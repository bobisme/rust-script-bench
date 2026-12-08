fn run(n, items) {
    let handler = n / 2;
    let kind = handler % 4 + 1;
    for event in items {
        if event[0] == kind {
            host_command(event[1], (handler + 1) * 100 + kind * 10 + event[2]);
        }
    }
    if n % 2 == 1 { -1 } else { 0 }
}
