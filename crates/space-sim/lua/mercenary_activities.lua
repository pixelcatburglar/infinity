-- Mercenary activities use the shared authored-content and gateway boundary.
register.content {
    key = 'mercenary_activities', schema_version = 1,
    content_version = 'mercenary-activities-r1', state_schema = 'mercenary_activities_v1',
    datasets = {}, operations = { 'Compile' }, progress_rules = {},
}
local function commit(context, _request)
    return context:content_commit('mercenary_activities')
end
register.gateway('eve_public.sovereignty.mercenaryden.activity.api.GetAllRequest', commit)
register.gateway('eve_public.sovereignty.mercenaryden.activity.api.GetForMercenaryDenRequest', commit)
register.gateway('eve_public.sovereignty.mercenaryden.activity.api.GetCapacityRequest', commit)
register.gateway('eve_public.sovereignty.mercenaryden.activity.api.StartRequest', commit)
