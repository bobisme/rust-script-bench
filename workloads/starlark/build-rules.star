def run(release, items):
    needed = {items[-1][0]: True}
    for row in reversed(items):
        if row[0] in needed:
            for dep in row[3:]:
                needed[dep] = True

    actions = []
    for row in items:
        target, standard, optimized = row[:3]
        if target in needed:
            tool = optimized if release == 1 and optimized else standard
            actions.append([target, tool] + row[3:])
    return actions
