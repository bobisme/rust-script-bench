class Bench {
  static run(n, items) {
    var balance = List.filled(n + 1, 10)
    var total = 0
    for (index in 0...items.count) {
      var event = items[index]
      var sender = event[0]
      var recipient = event[1]
      var amount = event[2]
      if (sender != recipient && amount > 0 && amount <= balance[sender]) {
        var proposed = balance[sender] - amount
        if (Host.authorize(sender, proposed) == 1) {
          balance[sender] = proposed
          balance[recipient] = balance[recipient] + amount
          total = total + Host.audit(index, balance[recipient])
        }
      }
    }
    for (account in 1..n) total = total + account * balance[account]
    return total
  }
}
