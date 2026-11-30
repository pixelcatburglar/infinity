-- Server-authored fields-and-deployables policy.
-- Compile maps the authored payload routing onto the typed definitions the
-- server executes mechanically; every dogma value is read from the SDE at
-- capture, never copied into content.
return {
    Compile = function(input)
        local authored = input.authored
        local payloads = {}
        for group, family in pairs(authored.payloads) do
            payloads[group + 0] = family
        end
        local lifecycle = authored.lifecycle
        if lifecycle ~= nil and (type(lifecycle) ~= 'table' or lifecycle.supported ~= true or lifecycle.interaction_extensions ~= true or lifecycle.qualifying ~= 'manual_anchor_lift') then
            error('invalid fields-deployables lifecycle capability')
        end
        local depot = lifecycle and lifecycle.depot
        if depot ~= nil and (type(depot) ~= 'table' or depot.expiry_destroy_all ~= true
            or depot.can_lifetime_seconds ~= 7200 or depot.renewal ~= 'owner_view_or_actual_mutation') then
            error('invalid fields-deployables depot policy')
        end
        local ordinary = lifecycle and lifecycle.ordinary
        if authored.version == '3-space-cargo' and ordinary == nil then
            error('ordinary container policy is required')
        end
        if (authored.version == '5-secure-containers' or authored.version == '6-mobile-cynos' or authored.version == '7-mobile-inhibitors') and (ordinary == nil or ordinary.secure == nil) then
            error('secure container policy is required')
        end
        if ordinary ~= nil and (type(ordinary) ~= 'table'
            or ordinary.jetcan_lifetime_seconds <= 0 or ordinary.create_cooldown_seconds <= 0
            or ordinary.physical_expiry_utc_hour < 0 or ordinary.physical_expiry_utc_hour >= 24) then
            error('invalid ordinary container policy')
        end
        local secure = ordinary and ordinary.secure
        if secure ~= nil and (type(secure) ~= 'table' or type(secure.lifetime_seconds) ~= 'number'
            or secure.lifetime_seconds <= 0 or type(secure.max_security) ~= 'number'
            or secure.max_security ~= secure.max_security or secure.max_security < -1 or secure.max_security > 1) then
            error('invalid secure container policy')
        end
        return {
            payloads = payloads,
            stasis_collection_id = authored.stasis_collection_id,
            tractors = authored.tractors,
            tractor_rules = authored.tractor_rules,
            cynos = authored.cynos,
            lifecycle = lifecycle,
        }
    end,
}
