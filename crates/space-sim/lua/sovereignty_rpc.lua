-- The host captures the authenticated request scope and returns the final wire value.
local function snapshot(ctx, args, kwargs)
    return ctx:content_snapshot('sovereignty')
end

register.rpc('sovMgr', 'GetSystemSovereigntyInfo', snapshot)
register.rpc('sovMgr', 'GetInfrastructureHubInfo', snapshot)
register.rpc('sovMgr', 'GetSovStructuresInfoForSolarSystem', snapshot)
register.rpc('sovMgr', 'GetSovStructuresInfoForLocalSolarSystem', snapshot)
register.rpc('allianceRegistry', 'GetAllianceSovereigntyStructuresInfo', snapshot)
register.rpc('allianceRegistry', 'GetCapitalSystemInfo', snapshot)
register.rpc('allianceRegistry', 'GetPrimeTimeInfo', snapshot)

local function commit(ctx, args, kwargs)
    return ctx:content_commit('sovereignty')
end
register.rpc('allianceRegistry', 'SetCapitalSystem', commit)
register.rpc('allianceRegistry', 'CancelCapitalSystemTransition', commit)
register.rpc('allianceRegistry', 'SetPrimeHour', commit)
