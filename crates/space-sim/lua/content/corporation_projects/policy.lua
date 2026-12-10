-- Pure project policy. All identifiers, full u64 caps and IEEE bit patterns are strings.
local function matches(node)
    if node.kind == "any" then return node.value end
    if node.kind == "equal" then
        for _, actual in ipairs(node.actual) do
            if actual == node.expected then return true end
        end
        return false
    end
    if node.kind == "all" then
        for _, child in ipairs(node.children) do if not matches(child) then return false end end
        return true
    end
    if node.kind == "one" then
        for _, child in ipairs(node.children) do if matches(child) then return true end end
        return false
    end
    error("invalid project predicate")
end
local function less(a, b)
    if #a ~= #b then return #a < #b end
    return a < b
end
-- Proleptic Gregorian civil conversion; seconds/nanos are bounded protobuf values.
-- Calendar-year expiry uses the final nanosecond of the anniversary's UTC date,
-- matching goalMessenger.create_goal's relativedelta + datetime.combine.
local function civil(days)
    local z = days + 719468
    local era = math.floor(z / 146097)
    local doe = z - era * 146097
    local yoe = math.floor((doe - math.floor(doe / 1460) + math.floor(doe / 36524) - math.floor(doe / 146096)) / 365)
    local y = yoe + era * 400
    local doy = doe - (365 * yoe + math.floor(yoe / 4) - math.floor(yoe / 100))
    local mp = math.floor((5 * doy + 2) / 153)
    local day = doy - math.floor((153 * mp + 2) / 5) + 1
    local month = mp + (mp < 10 and 3 or -9)
    return y + (month <= 2 and 1 or 0), month, day
end
local function ordinal(y, month, day)
    y = y - (month <= 2 and 1 or 0)
    local era = math.floor(y / 400)
    local yoe = y - era * 400
    local mp = month + (month > 2 and -3 or 9)
    local doy = math.floor((153 * mp + 2) / 5) + day - 1
    return era * 146097 + yoe * 365 + math.floor(yoe / 4) - math.floor(yoe / 100) + doy - 719468
end
local function valid_date(input)
    local now, nanos, due, due_nanos, minimum, years = input:date()
    if not now or not due then return true end
    if due < now + minimum or (due == now + minimum and due_nanos < nanos) then return false end
    local year, month, day = civil(math.floor(now / 86400))
    year = year + years
    local leap = year % 4 == 0 and (year % 100 ~= 0 or year % 400 == 0)
    if month == 2 and day == 29 and not leap then day = 28 end
    local end_exclusive = (ordinal(year, month, day) + 1) * 86400
    return due < end_exclusive
end
return {
    Create = function(input)
        local scalar, minimum, maximum = input:scalar()
        local valid = not scalar or (input:scalar_allowed() and not less(scalar, minimum) and not less(maximum, scalar))
        return { enabled = input:enabled(), valid = valid and valid_date(input), cap = input:cap(), include_implants = input:include_implants() }
    end,
    Match = function(input)
        return { matched = input:enabled() and matches(input:predicate()), include_implants = input:include_implants() }
    end,
}
