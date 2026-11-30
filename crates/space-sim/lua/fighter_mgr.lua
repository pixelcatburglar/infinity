-- Carrier fighter policy package. The read-only snapshot owner registers even
-- when the deployment publishes no dataset, so retained assets stay readable.
local function snapshot(ctx)
    return ctx:content_snapshot('fighters')
end

local function load(ctx, args, kwargs)
    return ctx:fighter('LoadFightersToTube', args, kwargs)
end

local function unload(ctx, args, kwargs)
    return ctx:fighter('UnloadTubeToFighterBay', args, kwargs)
end

local function launch(ctx, args, kwargs)
    return ctx:fighter('LaunchFightersFromTubes', args, kwargs)
end

local function recall(ctx, args, kwargs)
    return ctx:fighter('RecallFightersToTubes', args, kwargs)
end

local function movement(ctx, args, kwargs)
    return ctx:fighter('ExecuteMovementCommandOnFighters', args, kwargs)
end

local function abandon(ctx, args, kwargs)
    return ctx:fighter('CmdAbandonFighter', args, kwargs)
end

local function scoop(ctx, args, kwargs)
    return ctx:fighter('CmdScoopAbandonedFighterFromSpace', args, kwargs)
end

local function rearm_quote(ctx, args, kwargs)
    return ctx:fighter('GetFighterAbilityRearmPerChargeBonusTime', args, kwargs)
end

local function activate(ctx, args, kwargs)
    return ctx:fighter('CmdActivateAbilitySlots', args, kwargs)
end

local function deactivate(ctx, args, kwargs)
    return ctx:fighter('CmdDeactivateAbilitySlots', args, kwargs)
end

register.rpc('fighterMgr', 'GetFightersForShip', snapshot)
register.rpc('fighterMgr', 'ExecuteMovementCommandOnFighters', movement)
register.rpc('fighterMgr', 'GetFighterAbilityRearmPerChargeBonusTime', rearm_quote)
register.rpc('fighterMgr', 'LoadFightersToTube', load)
register.rpc('fighterMgr', 'UnloadTubeToFighterBay', unload)
register.rpc('fighterMgr', 'LaunchFightersFromTubes', launch)
register.rpc('fighterMgr', 'RecallFightersToTubes', recall)
register.rpc('fighterMgr', 'CmdAbandonFighter', abandon)
register.rpc('fighterMgr', 'CmdScoopAbandonedFighterFromSpace', scoop)
register.rpc('fighterMgr', 'CmdActivateAbilitySlots', activate)
register.rpc('fighterMgr', 'CmdDeactivateAbilitySlots', deactivate)

if content.data('fighterabilities') == nil then return end

register.content {
    key = 'fighters',
    schema_version = 1,
    content_version = '2',
    datasets = { 'fighterabilities' },
    state_schema = 'fighters_v1',
    operations = { 'Compile' },
    progress_rules = {},
}
