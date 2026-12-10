-- Exact content claims; Rust owns current authority, assets and atomic commits.
register.content {
    key = 'sov_upgrades', schema_version = 1, content_version = '2026.11-public-1',
    datasets = {}, state_schema = 'sov_upgrades_v1',
    operations = { 'Compile' }, progress_rules = {},
}
local function read(context, _request)
    return context:content_read('sov_upgrades')
end
local function commit(context, _request)
    return context:content_commit('sov_upgrades')
end
register.gateway('eve_public.sovereignty.hub.upgrade.api.GetDefinitionsRequest', read)
register.gateway('eve_public.sovereignty.hub.upgrade.api.GetHubUpgradesRequest', read)
register.gateway('eve_public.sovereignty.hub.upgrade.api.ProcessConfigurationRequest', commit)
register.gateway('eve_public.sovereignty.hub.upgrade.api.UninstallRequest', commit)
register.gateway('eve_public.sovereignty.hub.fuel.api.GetRequest', read)
register.gateway('eve_public.sovereignty.hub.fuel.api.AddRequest', commit)
