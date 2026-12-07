function run(release, items) {
    const needed = new Set([items[items.length - 1][0]]);
    for (let i = items.length - 1; i >= 0; i--) {
        const row = items[i];
        if (needed.has(row[0])) {
            for (let dep = 3; dep < row.length; dep++) needed.add(row[dep]);
        }
    }
    const actions = [];
    for (const [target, standard, optimized, ...deps] of items) {
        if (needed.has(target)) {
            actions.push([target, release === 1 && optimized ? optimized : standard, ...deps]);
        }
    }
    return actions;
}
