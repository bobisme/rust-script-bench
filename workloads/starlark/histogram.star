def run(n, items):
    counts = [0] * n
    for item in items:
        bucket = item % n
        counts[bucket] += 1
    score = 0
    for count in counts:
        score += count * count
    return score
