def run(depth, items):
    if depth < 0:
        level = -depth - 1
        host_command(level, 200 + level)
        return 0
    host_command(depth, 100 + depth)
    return -1 if depth == items[0] else 0
