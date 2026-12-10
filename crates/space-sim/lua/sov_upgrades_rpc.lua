-- The native host captures the caller and all arguments before invoking Lua.
local function submit(context, _args, _kwargs)
    return context:content_commit('sov_upgrades')
end
register.rpc('sovMgr', 'GetSovHubFuelAccessGroup', submit)
register.rpc('sovMgr', 'SetSovHubFuelAccessGroup', submit)
register.rpc('sovMgr', 'IsOnLocalSovHubFuelAccessGroup', submit)
