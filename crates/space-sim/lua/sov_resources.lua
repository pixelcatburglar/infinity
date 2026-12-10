-- Exact resource gateway orchestration; authority and wire validation stay native.
register.content {
    key = 'sov_infrastructure', schema_version = 1, content_version = '1',
    datasets = {}, state_schema = 'sov_infrastructure_v1',
    operations = { 'Compile' }, progress_rules = {},
}
local function read(context, _request)
    return context:content_read('sov_infrastructure')
end
register.gateway('eve_public.sovereignty.resource.planet.api.GetAllDefinitionsRequest', read)
register.gateway('eve_public.sovereignty.resource.planet.api.GetDefinitionsVersionRequest', read)
register.gateway('eve_public.sovereignty.resource.star.api.GetAllConfigurationsRequest', read)
register.gateway('eve_public.sovereignty.hub.api.GetResourcesRequest', read)
