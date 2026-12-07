def run(goal, events):
    kind, id, value = events[0]
    if kind == 0:
        return -(value + 1)
    if kind == 1 and goal >= 0:
        return goal * 17 + value * 3 + id + 1
    return 0
