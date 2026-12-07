local pending = {}

function run(_, events)
    local event = events[1]
    local kind, id, value = event[1], event[2], event[3]
    local job = pending[id]
    if kind == 0 then
        job = coroutine.create(function(goal, worker)
            local cost = coroutine.yield(-(goal + 1))
            return goal * 17 + cost * 3 + worker + 1
        end)
        pending[id] = job
        local ok, result = coroutine.resume(job, value, id)
        assert(ok, result)
        return result
    end
    pending[id] = nil
    if kind == 1 and job then
        local ok, result = coroutine.resume(job, value)
        assert(ok, result)
        return result
    end
    return 0
end
