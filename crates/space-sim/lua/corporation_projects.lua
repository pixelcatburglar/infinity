-- Corporation project requests share one request-bound read or commit authority.
register.content {
    key = "corporation_projects", schema_version = 1, content_version = "1",
    datasets = {}, state_schema = "corporation_projects_v1",
    operations = { "Create", "Match" }, progress_rules = {},
}
local function read(context, _request) return context:content_read("corporation_projects") end
local function commit(context, _request) return context:content_commit("corporation_projects") end
register.gateway("eve_public.goal.api.GetRequest", read)
register.gateway("eve_public.goal.api.GetCapacityRequest", read)
register.gateway("eve_public.goal.api.CreateRequest", commit)
register.gateway("eve_public.goal.api.CloseRequest", commit)
register.gateway("eve_public.goal.api.DeleteRequest", commit)
register.gateway("eve_public.goal.api.SetCurrentProgressRequest", commit)
register.gateway("eve_public.corporationgoal.api.GetActiveRequest", read)
register.gateway("eve_public.corporationgoal.api.GetInactiveRequest", read)
register.gateway("eve_public.corporationgoal.api.GetMineWithRewardsRequest", read)
register.gateway("eve_public.corporationgoal.api.GetMyContributorSummaryForGoalRequest", read)
register.gateway("eve_public.corporationgoal.api.GetContributorSummariesForGoalRequest", read)
register.gateway("eve_public.corporationgoal.api.RedeemMyRewardsRequest", commit)
