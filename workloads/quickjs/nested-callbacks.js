function run(depth, items) {
    if (depth < 0) {
        const level = -depth - 1;
        host_command(level, 200 + level);
        return 0;
    }
    host_command(depth, 100 + depth);
    return depth === items[0] ? -1 : 0;
}
