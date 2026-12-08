def run(n, items):
    output = []
    for id, line, size in items:
        if not line or line.startswith("#"):
            continue
        sep = line.find("=")
        key = line[:sep]
        if sep <= 0 or sep == len(line) - 1 or " " in key or "\t" in key:
            output.append([id, "0", size, "invalid-assignment"])
    return output
