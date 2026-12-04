fn run(n, items) {
    let balance = [];
    for account in 0..(n + 1) {
        balance.push(10);
    }
    let total = 0;
    for (event, index) in items {
        let sender = event[0];
        let recipient = event[1];
        let amount = event[2];
        if sender != recipient && amount > 0 && amount <= balance[sender] {
            let proposed = balance[sender] - amount;
            if host_authorize(sender, proposed) == 1 {
                balance[sender] = proposed;
                balance[recipient] += amount;
                total += host_audit(index, balance[recipient]);
            }
        }
    }
    for account in 1..(n + 1) {
        total += account * balance[account];
    }
    total
}
