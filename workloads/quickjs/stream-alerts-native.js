let buckets, watermark;

function run(width, items) {
    if (width === 0) {
        buckets = new Map();
        watermark = -1;
        return 0;
    }
    for (const [device, time, token] of items) {
        if (device === -1) {
            watermark = time;
            for (const key of [...buckets.keys()].sort((a, b) => a - b)) {
                const bucket = buckets.get(key);
                let visible = 0;
                for (const [id, timestamp] of bucket.events) {
                    if (timestamp <= time - width) bucket.events.delete(id);
                    else if (timestamp <= time) visible++;
                }
                const hot = visible >= 3;
                if (hot && !bucket.hot) host_command(key, time);
                bucket.hot = hot;
                if (bucket.events.size === 0) buckets.delete(key);
            }
        } else if (time > watermark) {
            if (!buckets.has(device)) buckets.set(device, {events: new Map(), hot: false});
            const events = buckets.get(device).events;
            if (!events.has(token)) events.set(token, time);
        }
    }
    return buckets.size;
}
