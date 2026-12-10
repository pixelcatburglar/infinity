-- Workforce content owns the source-count policy; native code owns authority.
register.content {
    key = 'workforce', schema_version = 1, content_version = '1',
    datasets = {}, state_schema = 'workforce_v1',
    operations = { 'Compile' }, progress_rules = {},
}
local function read(context, _request)
    return context:content_read('workforce')
end
local function commit(context, _request)
    return context:content_commit('workforce')
end
register.gateway('eve_public.sovereignty.hub.workforce.api.GetConfigurationRequest', read)
register.gateway('eve_public.sovereignty.hub.workforce.api.ConfigureRequest', commit)
register.gateway('eve_public.sovereignty.hub.workforce.api.GetStateRequest', read)
register.gateway('eve_public.sovereignty.hub.workforce.api.GetNetworkableHubsRequest', read)
