def run(n, items):
    request = items[0]
    for i in range(1, len(items)):
        rule = items[i]
        matches = True
        for field in range(4):
            if rule[field] != "*" and rule[field] != request[field]:
                matches = False
                break
        if matches:
            return [[rule[4], rule[5]]]
    return [["deny", "default"]]
