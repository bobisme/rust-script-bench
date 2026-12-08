function run(n, items) {
    const output = [];
    for (const [id, line, bytes] of items) {
        if (!line || line.startsWith("#")) continue;
        const sep = line.indexOf("=");
        const key = line.slice(0, sep);
        if (sep <= 0 || sep === line.length - 1 || key.includes(" ") || key.includes("\t")) {
            output.push([id, "0", bytes, "invalid-assignment"]);
        }
    }
    return output;
}
