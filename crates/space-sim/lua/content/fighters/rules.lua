-- Approved carrier fighter policy. Compile returns the typed slots Rust retains.
return {
    Compile = function(input)
        local authored = input.authored
        local dataset = input.dataset
        local function copy(source)
            local result = {}
            for index, item in pairs(source) do result[index] = item end
            return result
        end
        return {
            version = authored.version,
            stage_seconds = copy(authored.stage_seconds),
            shield_only = authored.shield_only,
            subhit_spill = authored.subhit_spill,
            independent_turret_rolls = authored.independent_turret_rolls,
            aoe_applications = authored.aoe_applications,
            tube_repairs_survivors_only = authored.tube_repairs_survivors_only,
            tube_replenishes_charges_only = authored.tube_replenishes_charges_only,
            space_rearm = authored.space_rearm,
            service_cost = authored.service_cost,
            cooldown_from_first_success = authored.cooldown_from_first_success,
            retain_cooldown_across_unload = authored.retain_cooldown_across_unload,
            leave_abandons_unlanded = authored.leave_abandons_unlanded,
            scoop_after_control_loss_only = authored.scoop_after_control_loss_only,
            classes = copy(dataset.classes),
            unused_ability_ids = copy(dataset.unused_ability_ids),
            abilities = copy(dataset.abilities),
            types = copy(dataset.types),
        }
    end,
}
