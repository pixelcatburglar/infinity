-- Original startup policy. ACHV remains the sole source of catalogue values.
-- Compilation selects method bindings and settlement semantics; it never runs
-- against live player state or exposes database operations.
local function Compile(input)
    local authored = input.authored
    if authored.version ~= 'achievement-progression-v1'
        or authored.matching ~= 'and_keys_or_values'
        or authored.scoring ~= 'incremental_milestone_points'
        or authored.rewards ~= 'all_milestone_rewards' then
        error('unsupported achievement policy')
    end
    local available, bindings = {}, {}
    for _, method in ipairs(authored.methods) do
        if available[method.method] ~= nil then error('duplicate achievement method policy') end
        available[method.method] = method
    end
    for _, method in ipairs(input.methods) do
        local binding = available[method]
        if binding == nil then error('achievement method lacks authored policy') end
        bindings[#bindings + 1] = binding
    end
    -- SecurityClassFromLevel uses 0/.45/.95. Achievement high-security
    -- eligibility includes safe-security systems; this is authored policy.
    local security_classes = {}
    for _, range in ipairs(authored.security_classes) do
        local systems = {}
        for _, system in ipairs(input.systems) do
            local level = system.security
            if (range.minimum_exclusive == nil or level > range.minimum_exclusive)
                and (range.minimum_inclusive == nil or level >= range.minimum_inclusive)
                and (range.maximum_exclusive == nil or level < range.maximum_exclusive) then
                systems[#systems + 1] = system.id
            end
        end
        security_classes[range.name] = systems
    end
    local settlements = {}
    for _, milestone in ipairs(input.milestones) do
        local reward_ids = {}
        if authored.rewards == 'all_milestone_rewards' then
            for _, reward in ipairs(milestone.reward_ids) do
                reward_ids[#reward_ids + 1] = reward
            end
        end
        local points = 0
        if authored.scoring == 'incremental_milestone_points' and not milestone.category then
            points = milestone.points
        end
        settlements[#settlements + 1] = {
            source = milestone.source, milestone = milestone.milestone,
            points = points, reward_ids = reward_ids
        }
    end
    return {
        bindings = bindings,
        settlements = settlements,
        scoring = authored.scoring,
        rewards = authored.rewards,
        matching = authored.matching,
        security_classes = security_classes
    }
end
return {Compile = Compile}
