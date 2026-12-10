-- Authored economy terms are compiled once, never executed by ticks or combat.
-- Development bonuses floor both endpoints before deterministic engine sampling.
-- The Seneschal roster is server-authored defensive content, not a claim of
-- retail fleet composition. Ships keep their real SDE dogma and NPC ownership.
return {
    Compile = function(input)
        for _, stage in ipairs(input.stages) do
            stage.yield_min = input.base_yield_min * (100 + stage.production_bonus_percent) // 100
            stage.yield_max = input.base_yield_max * (100 + stage.production_bonus_percent) // 100
            stage.production_bonus_percent = nil
        end
        input.base_yield_min = nil
        input.base_yield_max = nil
        return input
    end,
}
