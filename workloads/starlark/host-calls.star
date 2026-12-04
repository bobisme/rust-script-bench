def run(n, items):
    acc = 0
    for i in range(n):
        acc += host_step(i, i)
    return acc
