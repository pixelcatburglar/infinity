-- Freelance requests share the existing one-shot typed content capability.
register.content {
    key = "freelance_projects", schema_version = 1, content_version = "1.0.0",
    datasets = {}, state_schema = "freelance_projects_v1",
    operations = { "Create", "Match" }, progress_rules = {},
}
local function read(context, _request) return context:content_read("freelance_projects") end
local function commit(context, _request) return context:content_commit("freelance_projects") end
register.gateway("eve_public.freelance.project.api.CloseRequest", commit)
register.gateway("eve_public.freelance.project.api.CommitRequest", commit)
register.gateway("eve_public.freelance.project.api.CreateRequest", commit)
register.gateway("eve_public.freelance.project.api.GetAllBroadcastedRequest", read)
register.gateway("eve_public.freelance.project.api.GetAllActiveForCorporationRequest", read)
register.gateway("eve_public.freelance.project.api.GetAllActiveRequest", read)
register.gateway("eve_public.freelance.project.api.GetCommitLimitsRequest", read)
register.gateway("eve_public.freelance.project.api.GetAllCommittedRequest", read)
register.gateway("eve_public.freelance.project.api.GetCreationPricesRequest", read)
register.gateway("eve_public.freelance.project.api.GetCreationLimitsRequest", read)
register.gateway("eve_public.freelance.project.api.GetAllInactiveRequest", read)
register.gateway("eve_public.freelance.project.api.GetParticipationDetailsRequest", read)
register.gateway("eve_public.freelance.project.api.GetStatsRequest", read)
register.gateway("eve_public.freelance.project.api.GetRequest", read)
register.gateway("eve_public.freelance.project.api.GetForManagerRequest", read)
register.gateway("eve_public.freelance.project.api.GetAllUnredeemedRequest", read)
register.gateway("eve_public.freelance.project.api.KickRequest", commit)
register.gateway("eve_public.freelance.project.api.RedeemRewardRequest", commit)
register.gateway("eve_public.freelance.project.api.ResignRequest", commit)
register.gateway("eve_public.freelance.contributionmethod.definition.api.GetAllLatestRequest", read)
register.gateway("eve_public.freelance.contributionmethod.definition.api.GetAllLatestWithinMajorRequest", read)
register.gateway("eve_public.freelance.contributionmethod.itemdelivery.api.DeliverRequest", commit)
register.gateway("eve_public.freelance.contributionmethod.itemdelivery.api.GetStatusRequest", read)
