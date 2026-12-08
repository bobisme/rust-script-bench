def run(n, items):
    selected = 0
    best = -1000000
    for id, priority, travel in items:
        score = 4 * priority - travel
        if score > best or (score == best and id < selected):
            selected, best = id, score
    return selected
