-- Personal den economy; Rust owns authority, transactions and space combat.
register.content {
    key = 'mercenary_dens', schema_version = 1,
    content_version = '2026.12-economy-2', state_schema = 'mercenary_dens_v1',
    datasets = {}, operations = { 'Compile' }, progress_rules = {},
}
local function read(context, _request)
    return context:content_read('mercenary_dens')
end
local function commit(context, _request)
    return context:content_commit('mercenary_dens')
end
register.gateway('eve_public.sovereignty.mercenaryden.api.GetAsOwnerRequest', read)
register.gateway('eve_public.sovereignty.mercenaryden.api.GetAllOwnedRequest', read)
register.gateway('eve_public.sovereignty.mercenaryden.api.GetMaximumForCharacterRequest', read)
register.gateway('eve_public.sovereignty.mercenaryden.api.admin.ModifyAnarchyLevelRequest', commit)
register.gateway('eve_public.sovereignty.mercenaryden.api.admin.ModifyDevelopmentLevelRequest', commit)
