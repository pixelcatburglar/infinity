-- Original R1 activity policy. Rust compiles the JSON encounter graph once;
-- no Lua runs during combat, a tick, a shot or an NPC decision.
local policy = {}
function policy.Compile(input)
    return {
        version = input.version,
        generation_seconds = input.generation_seconds,
        capacity = input.capacity,
        expiry_seconds = input.expiry_seconds,
        reward_version = input.reward_version,
        development_impact = input.development_impact,
        anarchy_impact = input.anarchy_impact,
        infomorph_bonus = input.infomorph_bonus,
    }
end
return policy
