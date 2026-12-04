function run(n, items)
    local balance = {}
    for account = 1, n do
        balance[account] = 10
    end
    local total = 0
    for i, event in ipairs(items) do
        local sender, recipient, amount = event[1], event[2], event[3]
        if sender ~= recipient and amount > 0 and amount <= balance[sender] then
            local proposed = balance[sender] - amount
            if host_authorize(sender, proposed) == 1 then
                balance[sender] = proposed
                balance[recipient] = balance[recipient] + amount
                total = total + host_audit(i - 1, balance[recipient])
            end
        end
    end
    for account = 1, n do
        total = total + account * balance[account]
    end
    return total
end
