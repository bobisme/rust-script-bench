function run(n, items) {
    const request = items[0];
    for (let i = 1; i < items.length; i++) {
        const rule = items[i];
        let matches = true;
        for (let field = 0; field < 4; field++) {
            if (rule[field] !== "*" && rule[field] !== request[field]) {
                matches = false;
                break;
            }
        }
        if (matches) return [[rule[4], rule[5]]];
    }
    return [["deny", "default"]];
}
