var Levels = {"INFO": "info", "WARN": "warn", "ERR": "error"}
var Services = {"http-api": "web", "worker-api": "jobs"}

class Bench {
    static run(n, items) {
        var output = []
        for (row in items) {
            var level = Levels[row[1]]
            if (level != null) {
                var service = Services[row[0]] || row[0]
                var region = row.count == 4 && row[3] != "" ? row[3] : "unknown"
                var message = row[2].startsWith("token=") ? "[redacted]" : row[2]
                output.add([service, level, region, message])
            }
        }
        return output
    }
}
