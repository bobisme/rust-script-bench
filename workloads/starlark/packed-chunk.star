def run(n, items):
    edits = 0
    offset = n
    for i, tile in enumerate(items):
        index = offset + i
        if tile >= 250 and index % 7 == 0:
            host_command(index, tile - 128)
            edits += 1
    return edits
