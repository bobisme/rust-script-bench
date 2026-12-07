function run(goal, events)
    local event = events[1]
    local kind, id, value = event[1], event[2], event[3]
    if kind == 0 then return -(value + 1) end
    if kind == 1 and goal >= 0 then return goal * 17 + value * 3 + id + 1 end
    return 0
end
