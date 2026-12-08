function run(n, items) {
    const handler = Math.floor(n / 2);
    const kind = handler % 4 + 1;
    for (const [tag, worker, value] of items) {
        if (tag === kind) host_command(worker, (handler + 1) * 100 + kind * 10 + value);
    }
    return n % 2 === 1 ? -1 : 0;
}
