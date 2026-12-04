def run(n, items):
    acc = 0
    for i in range(n):
        acc = (acc * 31 + i) % 65521
    return acc
