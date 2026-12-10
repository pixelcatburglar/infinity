-- Ordinary Abyss has one Lua owner for its six exact remote calls.
register.content {
    key = 'abyssal', schema_version = 1, content_version = 'abyssal-authored-1',
    datasets = {}, state_schema = 'abyssal_v1',
    operations = { 'Compile' }, progress_rules = {},
}
local function submit(context, _args, _kwargs)
    return context:content_commit('abyssal')
end
register.rpc('abyssalMgr', 'AbyssalEntranceDeployment', submit)
register.rpc('abyssalMgr', 'AbyssalEntranceGateActivation', submit)
register.rpc('abyssalMgr', 'AbyssalGateActivation', submit)
register.rpc('abyssalMgr', 'AbyssalEndGateActivation', submit)
register.rpc('abyssalMgr', 'ClientIsReady', submit)
register.rpc('abyssal_content_manager', 'generate_abyss_npc_spawn_report', submit)
