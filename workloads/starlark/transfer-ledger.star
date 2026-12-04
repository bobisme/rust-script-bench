def run(n, items):
    balance = [10 for account in range(n + 1)]
    total = 0
    for index in range(len(items)):
        sender, recipient, amount = items[index]
        if sender != recipient and amount > 0 and amount <= balance[sender]:
            proposed = balance[sender] - amount
            if host_authorize(sender, proposed) == 1:
                balance[sender] = proposed
                balance[recipient] += amount
                total += host_audit(index, balance[recipient])
    for account in range(1, n + 1):
        total += account * balance[account]
    return total
