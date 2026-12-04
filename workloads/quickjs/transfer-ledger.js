function run(n, items) {
    const balance = Array(n + 1).fill(10);
    let total = 0;
    for (let index = 0; index < items.length; index++) {
        const [sender, recipient, amount] = items[index];
        if (sender === recipient || amount <= 0 || amount > balance[sender]) continue;
        const proposed = balance[sender] - amount;
        if (host_authorize(sender, proposed) === 1) {
            balance[sender] = proposed;
            balance[recipient] += amount;
            total += host_audit(index, balance[recipient]);
        }
    }
    for (let account = 1; account <= n; account++) total += account * balance[account];
    return total;
}
