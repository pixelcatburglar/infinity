-- Public terms and original site policy are frozen in this package's JSON.
-- The native allocator executes this single strategy, including retained terms.
return {
    Compile = function(input)
        if type(input.version) ~= 'string' or input.version == '' then error('missing version') end
        local seen = {}
        for _, upgrade in ipairs(input.upgrades) do
            if seen[upgrade.name] then error('duplicate installation type') end
            seen[upgrade.name] = true
            if upgrade.power_produced > 0 or upgrade.workforce_produced > 0 then
                if upgrade.mutually_exclusive_group ~= 'resource_conversion' then error('conversion requires exclusivity') end
                if upgrade.power_produced > 0 and upgrade.workforce_produced > 0 then error('invalid conversion cycle') end
            end
        end
        return 'priority_forward_local_only'
    end
}
