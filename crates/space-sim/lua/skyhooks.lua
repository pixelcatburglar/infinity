-- Exact skyhook content orchestration; identity, assets and wire remain native.
register.content {
    key = 'skyhooks', schema_version = 1, content_version = '1',
    datasets = {}, state_schema = 'skyhooks_v1',
    operations = { 'Compile' }, progress_rules = {},
}
local function read(context, _request)
    return context:content_read('skyhooks')
end
local function commit(context, _request)
    return context:content_commit('skyhooks')
end
register.gateway('eve_public.sovereignty.skyhook.api.GetRequest', read)
register.gateway('eve_public.sovereignty.skyhook.api.GetAllLocalRequest', read)
register.gateway('eve_public.sovereignty.skyhook.api.GetAllByCorporationRequest', read)
register.gateway('eve_public.sovereignty.skyhook.api.GetSolarSystemsWithTheftVulnerableSkyhooksRequest', read)
register.gateway('eve_public.sovereignty.skyhook.api.GetTheftVulnerableSkyhooksInSolarSystemRequest', read)
register.gateway('eve_public.sovereignty.skyhook.api.ActivateRequest', commit)
register.gateway('eve_public.sovereignty.skyhook.api.DeactivateRequest', commit)
register.gateway('eve_public.sovereignty.skyhook.api.admin.ModifyReagentsRequest', commit)
register.gateway('eve_public.sovereignty.skyhook.api.admin.ScheduleTheftVulnerabilityWindowRequest', commit)
