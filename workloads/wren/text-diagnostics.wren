class Bench {
    static run(n, items) {
        var output = []
        for (row in items) {
            var line = row[1]
            if (line == "" || line.startsWith("#")) continue
            var sep = line.indexOf("=")
            if (sep <= 0 || sep == line.bytes.count - 1 || line[0...sep].contains(" ") || line[0...sep].contains("\t")) {
                output.add([row[0], "0", row[2], "invalid-assignment"])
            }
        }
        return output
    }
}
