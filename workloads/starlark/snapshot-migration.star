def run(version, items):
    if version == 2:
        return items
    upgraded = []
    for worker, job, stock in items:
        upgraded.append([worker, job, stock, "none" if job == "0" else "normal"])
    return upgraded
