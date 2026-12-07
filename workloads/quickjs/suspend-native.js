const pending = new Map();

function* path(goal, id) {
    const cost = yield -(goal + 1);
    return goal * 17 + cost * 3 + id + 1;
}

function run(n, events) {
    const [kind, id, value] = events[0];
    if (kind === 0) {
        const job = path(value, id);
        pending.set(id, job);
        return job.next().value;
    }
    const job = pending.get(id);
    pending.delete(id);
    if (kind === 1 && job) return job.next(value).value;
    return 0;
}
