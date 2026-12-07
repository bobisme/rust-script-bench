function run(version, items) {
    if (version === 2) return items;
    return items.map(([worker, job, stock]) => [
        worker, job, stock, job === "0" ? "none" : "normal",
    ]);
}
