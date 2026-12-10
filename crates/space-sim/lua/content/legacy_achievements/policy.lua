-- Legacy task-tracker startup policy v1.
-- Source thresholds and eligibility come exclusively from imported static rows.
local function ServerRules(input, used)
    local rules = {}
    local function add(kind, event, measure, selectors)
        if not used[event] then return end
        selectors = selectors or {}
        rules[#rules + 1] = {
            kind = kind, event = event, measure = measure or 'count',
            type_ids = selectors.type_ids or {},
            group_ids = selectors.group_ids or {},
            exclude_group_ids = selectors.exclude_group_ids or {},
            slot_flags = selectors.slot_flags or {},
            effect_ids = selectors.effect_ids or {}
        }
    end
    add('NpcDestroyed', 'destroyHostileNPC')
    add('MiningCyclesCompleted', 'timesMined', 'cycles')
    add('OreMined', 'totalMined', 'quantity')
    add('MiningLaserActivated', 'activateMiningLaser')
    add('StargateJumped', 'stargateJumps')
    add('Docked', 'dockInStation')
    add('Undocked', 'undockFromStation')
    add('WarpCompleted', 'timesWarped')
    add('AgentConversationStarted', 'agentStartCount')
    add('AgentMissionRequested', 'agentMissionRequestedCount')
    add('MissionAccepted', 'agentAcceptCount')
    add('MissionCompleted', 'agentMissionCompletedCount')
    add('MarketBuyOrderPlaced', 'buyCount')
    add('MarketSellOrderPlaced', 'sellCount')
    add('ModuleFitted', 'fitItemCount')
    add('ModuleFitted', 'fitHiSlotCount', 'count', {slot_flags = input.symbols.high_slots})
    add('ModuleFitted', 'fitMedSlotCount', 'count', {slot_flags = input.symbols.medium_slots})
    add('ModuleFitted', 'fitLoSlotCount', 'count', {slot_flags = input.symbols.low_slots})
    add('ModuleFitted', 'fitProbeLauncher', 'count', {effect_ids = {input.symbols.probe_launching}})
    add('ChargesLoaded', 'loadChargesCount')
    add('ShipBoarded', 'shipBoarded')
    add('SkillTrainingStarted', 'skillTrainingStarted')
    add('SkillInjected', 'skillInjected')
    add('CorporationJoined', 'joinCorpCount')
    add('MailSent', 'mailSentCount')
    add('ContactAdded', 'contactAdded')
    add('ConversationInvited', 'inviteToConvoCount')
    add('ManufacturingInstalled', 'industryManufacturingJobStartedCount')
    add('ManufacturingDelivered', 'industryManufacturingJobDeliveredCount')
    add('WreckSalvaged', 'successfulSalvageCount')
    add('LossSettled', 'shipLossCount', 'count', {exclude_group_ids = {input.symbols.capsule_group}})
    add('LossSettled', 'podLossCount', 'count', {group_ids = {input.symbols.capsule_group}})
    add('ItemsReprocessed', 'finishedReprocessingCount')
    add('OreReprocessed', 'refineOreCount')
    add('DistributionSiteEntered', 'distributionSiteEnteredCount')
    add('WormholeEntered', 'enterWormhole')
    -- totalMinedSpecific is disabled and declares no resource filter. Do not
    -- reinterpret arbitrary ore as the missing specific-resource authority.
    return rules
end

local function Compile(input)
    local events, names = {}, {}
    for _, row in ipairs(input.events) do
        if events[row.key] ~= nil or names[row.name] ~= nil then
            error('duplicate legacy achievement event')
        end
        events[row.key], names[row.name] = row.name, true
    end
    local achievements, server_events = {}, {}
    for _, row in ipairs(input.achievements) do
        if row.id ~= row.key or row.embedded_key ~= row.key then
            error('legacy achievement key mismatch')
        end
        local conditions = {}
        for _, condition in ipairs(row.conditions) do
            local event = events[condition.statistic]
            if event == nil then error('unknown legacy achievement statistic') end
            conditions[#conditions + 1] = {event = event, target = condition.target}
            if not row.client then server_events[event] = true end
        end
        achievements[#achievements + 1] = {
            id = row.id,
            enabled = row.enabled,
            client = row.client,
            conditions = conditions
        }
    end
    return {achievements = achievements, rules = ServerRules(input, server_events)}
end
return {Compile = Compile}
