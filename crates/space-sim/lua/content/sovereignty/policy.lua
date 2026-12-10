-- Server-authored sovereignty policy; timestamps use FILETIME ticks.
return {
    -- Compile target selection once; the Rust analyzer game owns turns and authority.
    Recon = function(input)
        return {
            { type_id = input.hub_type_id, tier = input.board_tier,
                skills = input.analyzer_skills }
        }
    end,
    InitializeCapital = function(input, policy)
        if input.current_system ~= nil or input.first_appointment ~= nil
            or input.last_loss ~= nil or input.owned_count ~= 1
            or (input.not_before ~= nil and input.not_before > input.now) then
            return { kind = "unchanged" }
        end
        return { kind = "capital", current_system = input.system,
            not_before = input.now + policy.capital_cooldown_ticks }
    end,
    CapitalLost = function(input, policy)
        if input.current_system ~= input.system then return { kind = "unchanged" } end
        local deadline = input.now + policy.capital_cooldown_ticks
        if input.not_before ~= nil and input.not_before > deadline then deadline = input.not_before end
        return { kind = "capital_lost", not_before = deadline }
    end,
    SelfDestruct = function(input, policy)
        return { kind = "self_destruct", due = input.now + policy.self_destruct_ticks }
    end,
    Council = function(i, p)
        if i.operation == 'initialize_prime' then
            if i.prime == nil then i.prime = p.initial_prime_hour end
            return i
        end
        if i.prime == nil then i.prime = p.initial_prime_hour end
        local function later(a, b) if a == nil or a < b then return b end return a end
        local function cancel()
            i.pending = nil; i.epoch = nil; i.due = nil; i.version = nil
        end
        local function queue(system)
            i.pending = system; i.epoch = i.claims[system]
            i.due = later(i.not_before, i.now + p.transition_ticks)
            i.version = i.policy_version
        end
        local function appoint(system)
            i.current = system; i.appointed = i.now
            i.not_before = later(i.not_before, i.now + p.capital_cooldown_ticks)
            cancel()
        end
        if i.operation == 'ownership' then
            if i.current ~= nil and i.claims[i.current] == nil then
                i.current = nil; i.lost = i.now
                i.not_before = later(i.not_before, i.now + p.capital_cooldown_ticks)
            end
            if i.pending ~= nil and i.claims[i.pending] ~= i.epoch then cancel() end
            if i.pending ~= nil and i.not_before ~= nil then i.due = later(i.due, i.not_before) end
            if i.current == nil and i.pending == nil and i.count == 1 then
                for system in pairs(i.claims) do
                    if i.appointed == nil and i.lost == nil and (i.not_before == nil or i.not_before <= i.now) then
                        appoint(system)
                    else queue(system) end
                end
            end
        elseif i.operation == 'select' then
            if i.claims[i.system] == nil then error('capital candidate is not owned') end
            if i.current == i.system then cancel()
            elseif i.pending ~= i.system or i.epoch ~= i.claims[i.system] then queue(i.system) end
        elseif i.operation == 'cancel' then cancel()
        elseif i.operation == 'prime' then
            if i.hour < p.prime_min_hour or i.hour > p.prime_max_hour then error('invalid prime hour') end
            if i.hour == i.prime then i.new_prime = nil; i.prime_due = nil; i.prime_version = nil
            elseif i.hour ~= i.new_prime then
                i.new_prime = i.hour; i.prime_due = i.now + p.prime_delay_ticks
                i.prime_version = i.policy_version
            end
        elseif i.operation == 'advance_capital' or i.operation == 'advance_prime' then
            if i.operation == 'advance_capital' and i.pending ~= nil then
                if i.claims[i.pending] ~= i.epoch then cancel()
                elseif i.now >= i.due and (i.not_before == nil or i.now >= i.not_before) then appoint(i.pending) end
            end
            if i.operation == 'advance_prime' and i.prime_due ~= nil and i.now >= i.prime_due then
                i.prime = i.new_prime; i.new_prime = nil; i.prime_due = nil; i.prime_version = nil
            end
        else error('invalid alliance policy operation') end
        return i
    end,
    Window = function(i, p)
        local half = p.window_ticks / i.adm / 2
        return { start = i.prime - half, finish = i.prime + half }
    end,
    Campaign = function(operation, i, p)
        if operation == 'reinforce' then
            return math.floor(i.length * i.entropy)
        elseif operation == 'spawn' then
            if i.total >= p.total_limit then return nil end
            local draw = i.entropy
            if i.growth then
                if draw >= p.growth_probability then return nil end
                draw = draw / p.growth_probability
            end
            local eligible = {}
            for _, row in ipairs(i.systems) do
                if row.count < p.per_system_limit then
                    eligible[#eligible + 1] = row.system
                end
            end
            if #eligible == 0 then return nil end
            return eligible[math.floor(draw * #eligible) + 1]
        end
        error('invalid campaign policy operation')
    end,
}
