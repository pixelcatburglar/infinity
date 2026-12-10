-- The host owns the authenticated request, including targets and arguments.
local function submit(ctx, args, kwargs)
    return ctx:content_commit('skyhooks')
end

register.rpc('colonyResourcesMgr', 'GetMyCorporationSkyhooks', submit)
register.rpc('planetOrbitalRegistryBroker', 'GetSettingsInfo', submit)
register.rpc('planetOrbitalRegistryBroker', 'UpdateSettings', submit)
register.rpc('planetOrbitalRegistryBroker', 'GetTaxRate', submit)
register.rpc('sovMgr', 'AcquireSkyhooks', submit)
register.rpc('sovMgr', 'DestroySkyhooks', submit)
register.rpc('posMgr', 'AnchorOrbital', submit)
register.rpc('posMgr', 'UnanchorOrbital', submit)
