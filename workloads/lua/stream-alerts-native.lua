local buckets, watermark, live

function run(width, items)
    if width == 0 then
        buckets, watermark, live = {}, -1, 0
        return 0
    end
    for _, event in ipairs(items) do
        local device, time, token = event[1], event[2], event[3]
        if device == -1 then
            watermark = time
            local ordered = {}
            for key in pairs(buckets) do ordered[#ordered + 1] = key end
            table.sort(ordered)
            for _, key in ipairs(ordered) do
                local bucket = buckets[key]
                local retained, visible = 0, 0
                for id, timestamp in pairs(bucket.events) do
                    if timestamp <= time - width then
                        bucket.events[id] = nil
                    else
                        retained = retained + 1
                        if timestamp <= time then visible = visible + 1 end
                    end
                end
                local hot = visible >= 3
                if hot and not bucket.hot then host_command(key, time) end
                bucket.hot = hot
                if retained == 0 then
                    buckets[key] = nil
                    live = live - 1
                end
            end
        elseif time > watermark then
            local bucket = buckets[device]
            if not bucket then
                bucket = {events = {}, hot = false}
                buckets[device] = bucket
                live = live + 1
            end
            if bucket.events[token] == nil then bucket.events[token] = time end
        end
    end
    return live
end
