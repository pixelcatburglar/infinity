//! Shared SDE and client dogma/skills IDs; no lookup, state or runtime mechanics.
pub mod operations;
pub mod subsystems;
pub mod jump_drive;
pub mod remote_repair;
pub mod auxiliary;
pub mod dynamic_items; pub mod mining;
pub mod interdiction;
/// Client dogma/const.py `attributeRefitTicketType`.
pub const ATTR_REFIT_TICKET_TYPE: i32 = 5665;
/// Client dogma/const.py `attributeRefitTicketQuantity`.
pub const ATTR_REFIT_TICKET_QUANTITY: i32 = 5666;
/// Client dogma/const.py `attributeIsCapitalSize`.
pub const ATTR_IS_CAPITAL_SIZE: i32 = 1785;
/// Client dogma/const.py `attributeConsumptionType` (lines 341–344).
pub const ATTR_CONSUMPTION_TYPE: i32 = 713;
/// Client dogma/const.py `attributeConsumptionQuantity` (lines 341–344).
pub const ATTR_CONSUMPTION_QUANTITY: i32 = 714;
/// Client dogma/const.py `attributeWarpSpeedMultiplier`.
pub const ATTR_WARP_SPEED_MULTIPLIER: i32 = 600;
/// Client dogma/const.py `attributeBaseWarpSpeed`.
pub const ATTR_BASE_WARP_SPEED: i32 = 1281;
/// SDE dgmAttributeTypes: warpCapacitorNeed, capacitor per kilogram per AU.
pub const ATTR_WARP_CAPACITOR_NEED: i32 = 153;
/// Client dogma/const.py `attributeFighterCapacity`.
pub const ATTR_FIGHTER_CAPACITY: i32 = 2055;
/// Client dogma/const.py `attributeFleetHangarCapacity`.
pub const ATTR_FLEET_HANGAR_CAPACITY: i32 = 912;
/// Client dogma/const.py `attributeFrigateEscapeBayCapacity`.
pub const ATTR_FRIGATE_ESCAPE_BAY_CAPACITY: i32 = 3020;
/// Client dogma/const.py `attributeGeneralMiningHoldCapacity`.
pub const ATTR_GENERAL_MINING_HOLD_CAPACITY: i32 = 1556;
/// Client dogma/const.py `attributeShipMaintenanceBayCapacity`.
pub const ATTR_SHIP_MAINTENANCE_BAY_CAPACITY: i32 = 908;
/// Client dogma/const.py `attributeSpecialAmmoHoldCapacity`.
pub const ATTR_SPECIAL_AMMO_HOLD_CAPACITY: i32 = 1573;
/// Client dogma/const.py `attributeSpecialAsteroidHoldCapacity`.
pub const ATTR_SPECIAL_ASTEROID_HOLD_CAPACITY: i32 = 3227;
/// Client dogma/const.py `attributeSpecialBoosterHoldCapacity`.
pub const ATTR_SPECIAL_BOOSTER_HOLD_CAPACITY: i32 = 2657;
/// Client dogma/const.py `attributeSpecialColonyResourcesHoldCapacity`.
pub const ATTR_SPECIAL_COLONY_RESOURCES_HOLD_CAPACITY: i32 = 5646;
/// Client dogma/const.py `attributeSpecialCommandCenterHoldCapacity`.
pub const ATTR_SPECIAL_COMMAND_CENTER_HOLD_CAPACITY: i32 = 1646;
/// Client dogma/const.py `attributeSpecialCorpseHoldCapacity`.
pub const ATTR_SPECIAL_CORPSE_HOLD_CAPACITY: i32 = 2467;
/// Client dogma/const.py `attributeSpecialExpeditionHoldCapacity`.
pub const ATTR_SPECIAL_EXPEDITION_HOLD_CAPACITY: i32 = 5944;
/// Client dogma/const.py `attributeSpecialFilamentHoldCapacity`.
pub const ATTR_SPECIAL_FILAMENT_HOLD_CAPACITY: i32 = 5685;
/// Client dogma/const.py `attributeSpecialFuelBayCapacity`.
pub const ATTR_SPECIAL_FUEL_BAY_CAPACITY: i32 = 1549;
/// Client dogma/const.py `attributeSpecialGasHoldCapacity`.
pub const ATTR_SPECIAL_GAS_HOLD_CAPACITY: i32 = 1557;
/// Client dogma/const.py `attributeSpecialIceHoldCapacity`.
pub const ATTR_SPECIAL_ICE_HOLD_CAPACITY: i32 = 3136;
/// Client dogma/const.py `attributeSpecialIndustrialShipHoldCapacity`.
pub const ATTR_SPECIAL_INDUSTRIAL_SHIP_HOLD_CAPACITY: i32 = 1564;
/// Client dogma/const.py `attributeSpecialLargeShipHoldCapacity`.
pub const ATTR_SPECIAL_LARGE_SHIP_HOLD_CAPACITY: i32 = 1563;
/// Client dogma/const.py `attributeSpecialMaterialBayCapacity`.
pub const ATTR_SPECIAL_MATERIAL_BAY_CAPACITY: i32 = 1770;
/// Client dogma/const.py `attributeSpecialMediumShipHoldCapacity`.
pub const ATTR_SPECIAL_MEDIUM_SHIP_HOLD_CAPACITY: i32 = 1562;
/// Client dogma/const.py `attributeSpecialMineralHoldCapacity`.
pub const ATTR_SPECIAL_MINERAL_HOLD_CAPACITY: i32 = 1558;
/// Client dogma/const.py `attributeSpecialMobileDepotHoldCapacity`.
pub const ATTR_SPECIAL_MOBILE_DEPOT_HOLD_CAPACITY: i32 = 5325;
/// Client dogma/const.py `attributeSpecialPlanetaryCommoditiesHoldCapacity`.
pub const ATTR_SPECIAL_PLANETARY_COMMODITIES_HOLD_CAPACITY: i32 = 1653;
/// Client dogma/const.py `attributeSpecialQuafeHoldCapacity`.
pub const ATTR_SPECIAL_QUAFE_HOLD_CAPACITY: i32 = 1804;
/// Client dogma/const.py `attributeSpecialSalvageHoldCapacity`.
pub const ATTR_SPECIAL_SALVAGE_HOLD_CAPACITY: i32 = 1559;
/// Client dogma/const.py `attributeSpecialShipHoldCapacity`.
pub const ATTR_SPECIAL_SHIP_HOLD_CAPACITY: i32 = 1560;
/// Client dogma/const.py `attributeSpecialSmallShipHoldCapacity`.
pub const ATTR_SPECIAL_SMALL_SHIP_HOLD_CAPACITY: i32 = 1561;
/// Client dogma/const.py `attributeSpecialSubsystemHoldCapacity`.
pub const ATTR_SPECIAL_SUBSYSTEM_HOLD_CAPACITY: i32 = 2675;
/// Client dogma/const.py attributeCharisma, attributeIntelligence, attributeMemory,
/// attributePerception and attributeWillpower. Charisma-to-willpower order is
/// required for remap and bloodline value mapping.
pub const CHAR_ATTRIBUTES: [i64; 5] = [164, 165, 166, 167, 168];
/// Client dogma/const.py attributeImplantness.
pub const ATTR_IMPLANTNESS: i32 = 331;
/// Client dogma/const.py attributeBoosterness.
pub const ATTR_BOOSTERNESS: i32 = 1087;
/// Client dogma/const.py attributeBoosterDuration, in milliseconds.
pub const ATTR_BOOSTER_DURATION: i32 = 330;
/// Client dogma/const.py attributeBoosterMaxCharAgeHours.
pub const ATTR_BOOSTER_MAX_CHAR_AGE_HOURS: i32 = 1647;
/// Client dogma/const.py attributeBoosterLastInjectionDatetime, SDE days since Unix epoch.
pub const ATTR_BOOSTER_LAST_INJECTION_DATETIME: i32 = 2422;
/// Client dogma/const.py attributeNonDiminishingSkillInjectorUses.
pub const ATTR_NON_DIMINISHING_SKILL_INJECTOR_USES: i32 = 2806;
/// Client dogma/const.py attributeMaxJumpClones.
pub const ATTR_MAX_JUMP_CLONES: i32 = 979;
/// Client dogma/const.py `attributeMaxOperationalDistance`.
pub const ATTR_MAX_OPERATIONAL_DISTANCE: i32 = 715;
/// Client dogma/const.py attributeCloneJumpCoolDown.
pub const ATTR_CLONE_JUMP_COOLDOWN: i32 = 1921;
/// Client dogma/const.py attributeFollowsJumpClones.
pub const ATTR_FOLLOWS_JUMP_CLONES: i32 = 1916;
/// Client dogma/const.py attributeNonDestructible.
pub const ATTR_NON_DESTRUCTIBLE: i32 = 1890;
// SDE dogma attribute and effect IDs.
/// SDE dgmAttributeTypes: maxActiveDrones.
pub const ATTR_MAX_ACTIVE_DRONES: i32 = 352;
/// SDE dgmAttributeTypes: droneControlDistance.
pub const ATTR_DRONE_CONTROL_DISTANCE: i32 = 458;
/// SDE dgmAttributeTypes: droneBandwidth.
pub const ATTR_DRONE_BANDWIDTH: i32 = 1271;
/// SDE dgmAttributeTypes: droneBandwidthUsed.
pub const ATTR_DRONE_BANDWIDTH_USED: i32 = 1272;
/// SDE dgmAttributeTypes: droneIsAggressive.
pub const ATTR_DRONE_IS_AGGRESSIVE: i32 = 1275;
/// SDE dgmAttributeTypes: droneFocusFire.
pub const ATTR_DRONE_FOCUS_FIRE: i32 = 1297;
/// SDE dgmAttributeTypes: droneCapacity.
pub const ATTR_DRONE_CAPACITY: i32 = 283;
/// Client dogma/const.py: attributeEmpFieldRange.
pub const ATTR_EMP_FIELD_RANGE: i32 = 99;
/// SDE dgmEffects: skillEffect, skill-point bookkeeping rather than a modifier.
pub const EFFECT_SKILL: i32 = 132;
/// SDE dgmAttributeTypes: skillTimeConstant.
pub const ATTR_SKILL_TIME_CONSTANT: i32 = 275;
/// SDE dgmAttributeTypes: skillPoints.
pub const ATTR_SKILL_POINTS: i32 = 276;
/// SDE dgmAttributeTypes: skillLevel.
pub const ATTR_SKILL_LEVEL: i32 = 280;
/// SDE attributeID `socialMutator`: Social's per-level standing gain percent.
pub const ATTR_SOCIAL_MUTATOR: i32 = 438;
/// SDE attributeID `socialBonus`: the character's standing gain multiplier.
pub const ATTR_SOCIAL_BONUS: i32 = 362;
/// Client dogma/const.py: requiredSkill1 through requiredSkill6.
pub const ATTR_REQUIRED_SKILLS: [i32; 6] = [ATTR_REQUIRED_SKILL_1, 183, 184, 1285, 1289, 1290];
/// Client dogma/const.py: requiredSkill1Level through requiredSkill6Level.
pub const ATTR_REQUIRED_SKILL_LEVELS: [i32; 6] = [277, 278, 279, 1286, 1287, 1288];
/// Client dogma/const.py: attributeCpu.
pub const ATTR_CPU: i32 = 50;
/// Client dogma/const.py: attributeCpuLoad.
pub const ATTR_CPU_LOAD: i32 = 49;
/// Client dogma/const.py: attributeCpuOutput.
pub const ATTR_CPU_OUTPUT: i32 = 48;
/// Client dogma/const.py: attributePower.
pub const ATTR_POWER: i32 = 30;
/// Client dogma/const.py: attributePowerLoad.
pub const ATTR_POWER_LOAD: i32 = 15;
/// Client dogma/const.py: attributePowerOutput.
pub const ATTR_POWER_OUTPUT: i32 = 11;
/// Client dogma/const.py: attributeTurretSlotsLeft.
pub const ATTR_TURRET_SLOTS_LEFT: i32 = 102;
/// Client dogma/const.py: attributeLauncherSlotsLeft.
pub const ATTR_LAUNCHER_SLOTS_LEFT: i32 = 101;
/// Client dogma/const.py: attributeUpgradeLoad.
pub const ATTR_UPGRADE_LOAD: i32 = 1152;
/// Client dogma/const.py: attributeUpgradeCost.
pub const ATTR_UPGRADE_COST: i32 = 1153;
/// Client dogma/const.py: attributeUpgradeCapacity.
pub const ATTR_UPGRADE_CAPACITY: i32 = 1132;
/// Client dogma/const.py: attributeUpgradeSlotsLeft.
pub const ATTR_UPGRADE_SLOTS_LEFT: i32 = 1154;
/// Client dogma/const.py: attributeSlots.
pub const ATTR_SLOTS: i32 = 47;
/// Client dogma/const.py: effectTurretFitted.
pub const EFFECT_TURRET_FITTED: i32 = 42;
/// Client dogma/const.py: effectLauncherFitted.
pub const EFFECT_LAUNCHER_FITTED: i32 = 40;
/// Client dogma/const.py: effectRigSlot.
pub const EFFECT_RIG_SLOT: i32 = 2663;
/// Client dogma/const.py `effectLoPower`.
pub const EFFECT_LO_POWER: i32 = 11;
/// Client dogma/const.py `effectHiPower`.
pub const EFFECT_HI_POWER: i32 = 12;
/// Client dogma/const.py `effectMedPower`.
pub const EFFECT_MED_POWER: i32 = 13;
/// SDE dgmAttributeTypes: damageMultiplier.
pub const ATTR_DAMAGE_MULTIPLIER: i32 = 64;
/// SDE dgmAttributeTypes: rateOfFire.
pub const ATTR_RATE_OF_FIRE: i32 = 51;
/// SDE dgmAttributeTypes: emDamage.
pub const ATTR_EM_DAMAGE: i32 = 114;
/// SDE dgmAttributeTypes: thermalDamage.
pub const ATTR_THERMAL_DAMAGE: i32 = 118;
/// SDE dgmAttributeTypes: kineticDamage.
pub const ATTR_KINETIC_DAMAGE: i32 = 117;
/// SDE dgmAttributeTypes: explosiveDamage.
pub const ATTR_EXPLOSIVE_DAMAGE: i32 = 116;
/// SDE dgmAttributeTypes: mass.
pub const ATTR_MASS: i32 = 4;
/// SDE dgmAttributeTypes: hp (structure hitpoint capacity).
pub const ATTR_STRUCTURE_HP: i32 = 9;
/// SDE dgmAttributeTypes: capacity.
pub const ATTR_CAPACITY: i32 = 38;
/// SDE dgmAttributeTypes: volume.
pub const ATTR_VOLUME: i32 = 161;
/// SDE dgmAttributeTypes: radius.
pub const ATTR_RADIUS: i32 = 162;
/// SDE dgmAttributeTypes: maxVelocity (also used for missiles).
pub const ATTR_MAX_VELOCITY: i32 = 37;
/// Client dogma/const.py: attributeDamageMultiplierBonusPerCycle.
pub const ATTR_DAMAGE_MULTIPLIER_BONUS_PER_CYCLE: i32 = 2733;
/// Client dogma/const.py: attributeDamageMultiplierBonusMax.
pub const ATTR_DAMAGE_MULTIPLIER_BONUS_MAX: i32 = 2734;
/// Client dogma/const.py: attributeDamageMultiplierBonusCurrent.
pub const ATTR_DAMAGE_MULTIPLIER_BONUS_CURRENT: i32 = 5804;
/// Client dogma/const.py: attributeDamageMultiplierBonusMaxTimestamp.
pub const ATTR_DAMAGE_MULTIPLIER_BONUS_MAX_TIMESTAMP: i32 = 5818;
/// SDE dgmAttributeTypes: speedFactor.
pub const ATTR_SPEED_FACTOR: i32 = 20;
/// Client dogma/const.py: attributeSpeedFactorInterim.
pub const ATTR_SPEED_FACTOR_INTERIM: i32 = 2148;
/// Client dogma/const.py: attributeWarpScrambleStatus.
pub const ATTR_WARP_SCRAMBLE_STATUS: i32 = 104;
/// SDE dgmAttributeTypes: gateScrambleStatus.
pub const ATTR_GATE_SCRAMBLE_STATUS: i32 = 1973;
/// SDE dgmAttributeTypes: warpScrambleRange (interdiction probe field radius).
pub const ATTR_WARP_SCRAMBLE_RANGE: i32 = 103;
/// SDE dgmAttributeTypes: stasisWebifierResistance (default 1.0).
pub const ATTR_STASIS_WEBIFIER_RESISTANCE: i32 = 2115;

/// SDE dgmAttributeTypes: warpBubbleImmune.
pub const ATTR_WARP_BUBBLE_IMMUNE: i32 = 1538;
/// Client dogma/const.py: attributeActivationBlocked.
pub const ATTR_ACTIVATION_BLOCKED: i32 = 1349;
/// Client dogma/const.py: attributeActivationBlockedStrenght (client spelling).
pub const ATTR_ACTIVATION_BLOCKED_STRENGTH: i32 = 1350;
/// SDE dgmAttributeTypes: agility.
pub const ATTR_AGILITY: i32 = 70;
/// SDE dgmAttributeTypes: signatureRadius.
pub const ATTR_SIGNATURE_RADIUS: i32 = 552;
/// SDE dgmAttributeTypes: maxRange.
pub const ATTR_MAX_RANGE: i32 = 54;
/// dogma/const.py: compressibleItemsTypeList.
pub const ATTR_COMPRESSIBLE_ITEMS_TYPE_LIST: i32 = 3255;
/// SDE dgmAttributeTypes: activationRequiresActiveIndustrialCore.
pub const ATTR_ACTIVATION_REQUIRES_ACTIVE_INDUSTRIAL_CORE: i32 = 3265;
/// Client dogma/const.py: attributeValidTargetWhitelist (a type-list ID).
pub const ATTR_VALID_TARGET_WHITELIST: i32 = 5745;
/// Client dogma/const.py: attributeDotDuration (ms).
pub const ATTR_DOT_DURATION: i32 = 5735;
/// Client dogma/const.py: attributeDotMaxDamagePerTick.
pub const ATTR_DOT_MAX_DAMAGE_PER_TICK: i32 = 5736;
/// Client dogma/const.py: attributeDotMaxHPPercentagePerTick (percent).
pub const ATTR_DOT_MAX_HP_PERCENTAGE_PER_TICK: i32 = 5737;
/// Client dogma/const.py: attributeBreacherPodDamageResistance (default 1.0).
pub const ATTR_BREACHER_POD_DAMAGE_RESISTANCE: i32 = 6255;
/// Client dogma/const.py: attributeBreacherPodActivatedDamageReceivedPercentage.
pub const ATTR_BREACHER_POD_ACTIVATED_DAMAGE_RECEIVED_PERCENTAGE: i32 = 6257;
/// SDE dgmAttributeTypes: maxTractorVelocity.
pub const ATTR_MAX_TRACTOR_VELOCITY: i32 = 1045;
/// SDE dgmAttributeTypes: accessDifficultyBonus.
pub const ATTR_ACCESS_DIFFICULTY_BONUS: i32 = 902;
/// SDE dgmAttributeTypes: moduleReactivationDelay.
pub const ATTR_REACTIVATION_DELAY: i32 = 669;
/// SDE dgmAttributeTypes: cloakingTargetingDelay.
pub const ATTR_TARGETING_DELAY: i32 = 560;
/// SDE dgmAttributeTypes: disallowRepeatingActivation.
pub const ATTR_DISALLOW_REPEATING_ACTIVATION: i32 = 1014;
/// SDE dgmAttributeTypes: disallowAssistance.
pub const ATTR_DISALLOW_ASSISTANCE: i32 = 854;
/// Client dogma/const.py `attributeDisallowEarlyDeactivation`.
pub const ATTR_DISALLOW_EARLY_DEACTIVATION: i32 = 906;
/// Client dogma/const.py attributeDuration.
pub const ATTR_DURATION: i32 = 73;
/// SDE dgmAttributeTypes: duration, the module's activation length in milliseconds.
pub const ATTR_MODULE_DURATION: i32 = 2788;
/// SDE dgmAttributeTypes: disallowCloaking.
pub const ATTR_DISALLOW_CLOAKING: i32 = 2454;
/// SDE dgmAttributeTypes: disallowDocking.
pub const ATTR_DISALLOW_DOCKING: i32 = 2354;
/// SDE dgmAttributeTypes: disallowDriveJumping, the capital-drive lock.
pub const ATTR_DISALLOW_DRIVE_JUMPING: i32 = 2453;
/// SDE dgmAttributeTypes: disallowTethering.
pub const ATTR_DISALLOW_TETHERING: i32 = 2343;
/// SDE dgmAttributeTypes: requiredSkill1..3 used by industrial invulnerability collections.
pub const ATTR_INDUSTRIAL_REQUIRED_SKILLS: [i32; 3] = [3300, 3319, 3421];
/// SDE dgmAttributeTypes: requiredSkill1 for the industrial invulnerability skill lock.
pub const ATTR_INDUSTRIAL_REQUIRED_SKILL: i32 = 24242;
/// SDE dgmAttributeTypes: industrial invulnerability eligibility; a positive effective value admits a hull.
pub const ATTR_INDUSTRIAL_INVULNERABILITY_ELIGIBLE: i32 = 2464;
/// Client dogma/const.py `attributeStanceSwitchTime`: hull stance switch
/// cooldown in milliseconds.
pub const ATTR_STANCE_SWITCH_TIME: i32 = 1985;
/// SDE dgmAttributeTypes: quantity.
pub const ATTR_QUANTITY: i32 = 805;
/// SDE dgmAttributeTypes: isOnline.
pub const ATTR_IS_ONLINE: i32 = 2;
/// SDE dgmAttributeTypes: explosionDelay (also used for probe lifetime).
pub const ATTR_EXPLOSION_DELAY: i32 = 281;
/// SDE dgmAttributeTypes: capacitorCapacity.
pub const ATTR_CAPACITOR_CAPACITY: i32 = 482;
/// Client dogma/const.py: attributeCapacitorBonus.
pub const ATTR_CAPACITOR_BONUS: i32 = 67;
/// Client dogma/const.py: attributeEnergyNeutralizerAmount.
pub const ATTR_ENERGY_NEUTRALIZER_AMOUNT: i32 = 97;
/// Client dogma/const.py: attributePowerTransferAmount.
pub const ATTR_POWER_TRANSFER_AMOUNT: i32 = 90;
/// Client dogma/const.py: attributeNosOverride.
pub const ATTR_NOS_OVERRIDE: i32 = 1945;
/// SDE dgmAttributeTypes: shieldCapacity.
pub const ATTR_SHIELD_CAPACITY: i32 = 263;
/// SDE dgmAttributeTypes: charge.
pub const ATTR_CHARGE: i32 = 18;
/// SDE dgmAttributeTypes: shieldCharge.
pub const ATTR_SHIELD_CHARGE: i32 = 264;
/// SDE dgmAttributeTypes: armorDamage.
pub const ATTR_ARMOR_DAMAGE: i32 = 266;
/// Client dogma/const.py: attributeCrystalDamageEnabled.
pub const ATTR_CRYSTAL_DAMAGE_ENABLED: i32 = 786;
/// SDE dgmAttributeTypes: damage (hull damage), not hitpoint capacity hp (9).
pub const ATTR_HULL_DAMAGE: i32 = 3;
/// SDE dgmAttributeTypes: requiredSkill1.
pub const ATTR_REQUIRED_SKILL_1: i32 = 182;
/// Client skills/skillConst.py: skill_max_level.
pub const MAX_SKILL_LEVEL: i32 = 5;
/// SDE dgmEffects: online; an effect ID, not an effect category.
pub const EFFECT_ONLINE: i64 = 16;
/// SDE dgmEffects: moduleBonusMicrowarpdrive.
pub const EFFECT_MICROWARPDRIVE: i32 = 6730;
/// SDE dgmEffects: moduleBonusAfterburner.
pub const EFFECT_AFTERBURNER: i32 = 6731;
/// SDE dgmEffects: surveyScan; fittingScreen/pythonEffects.py: FakeSurveyScan.
pub const EFFECT_SURVEY_SCAN: i32 = 81;

/// SDE dgmEffects: targetAttack.
pub const EFFECT_TARGET_ATTACK: i32 = 10;
/// SDE dgmEffects: projectileFired.
pub const EFFECT_PROJECTILE_FIRED: i32 = 34;
/// SDE dgmEffects: targetDisintegratorAttack.
pub const EFFECT_TARGET_DISINTEGRATOR_ATTACK: i32 = 6995;
/// SDE dgmEffects: gunneryMaxRangeFalloffTrackingSpeedBonus.
pub const EFFECT_GUNNERY_MAX_RANGE_FALLOFF_TRACKING_SPEED_BONUS: i32 = 4559;
/// SDE dgmEffects: useMissiles.
pub const EFFECT_USE_MISSILES: i32 = 101;
/// SDE dgmEffects: defenderMissileLaunching; charge-content admission only.
pub const EFFECT_DEFENDER_MISSILE_LAUNCHING: i32 = 103;
/// SDE dgmEffects: dotMissileLaunching, the SCARAB breacher pod charge effect.
pub const EFFECT_DOT_MISSILE_LAUNCHING: i32 = 12174;
/// Client dogma/const.py: effectModuleBonusBreacherPodDamageControl.
pub const EFFECT_MODULE_BONUS_BREACHER_POD_DAMAGE_CONTROL: i32 = 12916;
/// SDE dbuffCollections: BPDC Damage Received Percentage, the timed source
/// folding `breacherPodActivatedDamageReceivedPercentage` into
/// `breacherPodDamageResistance` with Minimum/PostPercent.
pub const DBUFF_BPDC_DAMAGE_RECEIVED_PERCENTAGE: i32 = 2600;
/// SDE dgmEffects: shieldBoosting.
pub const EFFECT_SHIELD_BOOSTING: i32 = 4;
/// SDE dgmEffects: armorRepair.
pub const EFFECT_ARMOR_REPAIR: i32 = 27;
/// SDE dgmEffects: structureRepair.
pub const EFFECT_STRUCTURE_REPAIR: i32 = 26;
/// SDE dgmEffects: miningLaser.
pub const EFFECT_MINING_LASER: i32 = 67;
/// SDE dgmEffects: miningClouds.
pub const EFFECT_MINING_CLOUDS: i32 = 2726;
/// SDE dgmEffects: mining.
pub const EFFECT_MINING: i32 = 17;
/// SDE dgmEffects: doHacking.
pub const EFFECT_HACKING: i32 = 1738;
/// SDE dgmEffects: probeLaunching.
pub const EFFECT_PROBE_LAUNCHING: i32 = 3793;
/// SDE dgmEffects: empWave.
pub const EFFECT_EMP_WAVE: i32 = 38;
/// SDE dgmEffects: ChainLightning.
pub const EFFECT_CHAIN_LIGHTNING: i32 = 8037;
/// SDE dgmEffects: entityChainLightning.
pub const EFFECT_ENTITY_CHAIN_LIGHTNING: i32 = 8088;
/// SDE dgmEffects: fueledArmorRepair.
pub const EFFECT_FUELED_ARMOR_REPAIR: i32 = 5275;
/// SDE dgmEffects: fueledShieldBoosting.
pub const EFFECT_FUELED_SHIELD_BOOSTING: i32 = 4936;
/// SDE dgmEffects: powerBooster.
pub const EFFECT_POWER_BOOSTER: i32 = 48;
/// SDE dgmEffects: energyNeutralizerFalloff.
pub const EFFECT_ENERGY_NEUTRALIZER_FALLOFF: i32 = 6187;
/// SDE dgmEffects: entityEnergyNeutralizerFalloff.
pub const EFFECT_ENTITY_ENERGY_NEUTRALIZER_FALLOFF: i32 = 6691;
/// SDE dgmEffects: energyNosferatuFalloff.
pub const EFFECT_ENERGY_NOSFERATU_FALLOFF: i32 = 6197;
/// SDE dgmEffects: shipModuleRemoteCapacitorTransmitter.
pub const EFFECT_REMOTE_CAPACITOR_TRANSMITTER: i32 = 6184;
/// SDE dgmEffects: shipModuleRemoteArmorRepairer.
pub const EFFECT_REMOTE_ARMOR_REPAIRER: i32 = 6188;
/// SDE dgmEffects: shipModuleRemoteHullRepairer.
pub const EFFECT_REMOTE_HULL_REPAIRER: i32 = 6185;
/// SDE dgmEffects: shipModuleRemoteShieldBooster.
pub const EFFECT_REMOTE_SHIELD_BOOSTER: i32 = 6186;
/// SDE dgmEffects: npcEntityRemoteArmorRepairer.
pub const EFFECT_NPC_REMOTE_ARMOR_REPAIRER: i32 = 6687;
/// SDE dgmEffects: npcEntityRemoteHullRepairer.
pub const EFFECT_NPC_REMOTE_HULL_REPAIRER: i32 = 6689;
/// SDE dgmEffects: npcEntityRemoteShieldBooster.
pub const EFFECT_NPC_REMOTE_SHIELD_BOOSTER: i32 = 6688;
/// SDE dgmEffects: shipModuleAncillaryRemoteArmorRepairer.
pub const EFFECT_ANCILLARY_REMOTE_ARMOR_REPAIRER: i32 = 6651;
/// SDE dgmEffects: shipModuleAncillaryRemoteShieldBooster.
pub const EFFECT_ANCILLARY_REMOTE_SHIELD_BOOSTER: i32 = 6652;
/// SDE dgmEffects: ShipModuleRemoteArmorMutadaptiveRepairer.
pub const EFFECT_MUTADAPTIVE_REMOTE_ARMOR_REPAIRER: i32 = 7166;
/// Client dogma/const.py: attributeScanGravimetricStrength.
pub const ATTR_SCAN_GRAVIMETRIC_STRENGTH: i32 = 211;
/// Client dogma/const.py: attributeScanLadarStrength.
pub const ATTR_SCAN_LADAR_STRENGTH: i32 = 209;
/// Client dogma/const.py: attributeScanMagnetometricStrength.
pub const ATTR_SCAN_MAGNETOMETRIC_STRENGTH: i32 = 210;
/// Client dogma/const.py: attributeScanRadarStrength.
pub const ATTR_SCAN_RADAR_STRENGTH: i32 = 208;
/// SDE dgmEffects: remoteECMFalloff.
pub const EFFECT_REMOTE_ECM_FALLOFF: i32 = 6470;
/// SDE dgmEffects: entityECMFalloff.
pub const EFFECT_ENTITY_ECM_FALLOFF: i32 = 6695;
/// SDE dgmEffects: ECMBurstJammer.
pub const EFFECT_ECM_BURST_JAMMER: i32 = 6714;
/// SDE dgmEffects: cloaking.
pub const EFFECT_CLOAKING: i32 = 607;
/// SDE dgmEffects: cloakingPrototype.
pub const EFFECT_CLOAKING_PROTOTYPE: i32 = 5945;
/// SDE dgmEffects: cloakingWarpSafe.
pub const EFFECT_CLOAKING_WARP_SAFE: i32 = 980;
/// SDE dgmEffects: microJumpDrive.
pub const EFFECT_MICRO_JUMP_DRIVE: i32 = 4921;
/// SDE dgmEffects: salvaging.
pub const EFFECT_SALVAGING: i32 = 2757;
/// SDE dgmEffects: salvageDroneEffect.
pub const EFFECT_SALVAGE_DRONE: i32 = 5163;
/// SDE dgmEffects: tractorBeamCan.
pub const EFFECT_TRACTOR_BEAM: i32 = 2255;
/// SDE dgmEffects: cargoScan.
pub const EFFECT_CARGO_SCAN: i32 = 47;
/// SDE dgmEffects: shipScan.
pub const EFFECT_SHIP_SCAN: i32 = 46;
/// SDE dgmEffects: targetHostiles.
pub const EFFECT_TARGET_HOSTILES: i32 = 55;
/// SDE dgmEffects: targetPassively.
pub const EFFECT_TARGET_PASSIVELY: i32 = 54;
/// SDE dgmEffects: bombLaunching.
pub const EFFECT_BOMB_LAUNCHING: i32 = 2971;
/// SDE dgmEffects: remoteWebifierFalloff.
pub const EFFECT_REMOTE_WEBIFIER_FALLOFF: i32 = 6426;
/// SDE dgmEffects: remoteWebifierEntity.
pub const EFFECT_REMOTE_WEBIFIER_ENTITY: i32 = 6690;
/// SDE dgmEffects: warpDisrupt.
pub const EFFECT_WARP_DISRUPT: i32 = 39;
/// SDE dgmEffects: warpScrambleBlockMWDWithNPCEffect.
pub const EFFECT_WARP_SCRAMBLE: i32 = 5934;
/// SDE dgmEffects: remoteTargetPaintFalloff.
pub const EFFECT_REMOTE_TARGET_PAINT_FALLOFF: i32 = 6425;
/// SDE dgmEffects: remoteTargetPaintEntity.
pub const EFFECT_REMOTE_TARGET_PAINT_ENTITY: i32 = 6692;
/// SDE dgmEffects: remoteSensorDampFalloff.
pub const EFFECT_REMOTE_SENSOR_DAMP_FALLOFF: i32 = 6422;
/// SDE dgmEffects: remoteSensorDampEntity.
pub const EFFECT_REMOTE_SENSOR_DAMP_ENTITY: i32 = 6693;
/// SDE dgmEffects: shipModuleTrackingDisruptor.
pub const EFFECT_TRACKING_DISRUPTOR: i32 = 6424;
/// SDE dgmEffects: npcEntityWeaponDisruptor.
pub const EFFECT_NPC_WEAPON_DISRUPTOR: i32 = 6694;
/// SDE dgmEffects: shipModuleGuidanceDisruptor.
pub const EFFECT_GUIDANCE_DISRUPTOR: i32 = 6423;
/// SDE dgmEffects: remoteSensorBoostFalloff.
pub const EFFECT_REMOTE_SENSOR_BOOST: i32 = 6427;
/// SDE dgmEffects: shipModuleRemoteTrackingComputer.
pub const EFFECT_REMOTE_TRACKING_COMPUTER: i32 = 6428;
/// SDE dgmEffects: cynosuralGeneration.
pub const EFFECT_CYNO_GENERATION: i32 = 2857;
/// SDE dgmEffects: cloneJumpAccepting.
pub const EFFECT_CLONE_JUMP_ACCEPTING: i32 = 2858;
/// SDE dgmEffects: industrialCompactCoreEffect2.
pub const EFFECT_INDUSTRIAL_COMPACT_CORE: i32 = 8119;
/// SDE dgmEffects: industrialCoreEffect2.
pub const EFFECT_INDUSTRIAL_CORE: i32 = 4575;
/// SDE dgmEffects: jumpPortalGeneration.
pub const EFFECT_JUMP_PORTAL: i32 = 2152;
/// SDE dgmEffects: jumpPortalGenerationBO.
pub const EFFECT_JUMP_PORTAL_BO: i32 = 3674;
/// SDE dgmEffects: moduleBonusBastionModule.
pub const EFFECT_BASTION: i32 = 6658;
/// SDE dgmEffects: moduleBonusSacribisBastion.
pub const EFFECT_SACRIBIS_BASTION: i32 = 11692;
/// SDE dgmEffects: moduleBonusSiegeModule.
pub const EFFECT_SIEGE: i32 = 6582;
/// SDE dgmEffects: moduleBonusTriageModule.
pub const EFFECT_TRIAGE: i32 = 6581;
/// SDE dgmEffects: moduleBonusStellianTriageModule.
pub const EFFECT_STELLIAN_TRIAGE: i32 = 12248;
/// SDE dgmEffects: adaptiveArmorHardener.
pub const EFFECT_ADAPTIVE_ARMOR_HARDENER: i32 = 4928;
/// SDE dgmEffects: shipModuleFocusedWarpDisruptionScript.
pub const EFFECT_FOCUSED_WARP_DISRUPTION_SCRIPT: i32 = 6849;
/// SDE dgmEffects: shipModuleFocusedWarpScramblingScript.
pub const EFFECT_FOCUSED_WARP_SCRAMBLING_SCRIPT: i32 = 6848;
/// SDE dgmAttributeTypes: falloff.
pub const ATTR_FALLOFF: i32 = 158;
/// SDE dgmAttributeTypes: armor_hp.
pub const ATTR_ARMOR_HP: i32 = 265;
/// SDE dgmAttributeTypes: shield_em_damage_resonance.
pub const ATTR_SHIELD_EM_DAMAGE_RESONANCE: i32 = 271;
/// SDE dgmAttributeTypes: shield_thermal_damage_resonance.
pub const ATTR_SHIELD_THERMAL_DAMAGE_RESONANCE: i32 = 274;
/// SDE dgmAttributeTypes: shield_kinetic_damage_resonance.
pub const ATTR_SHIELD_KINETIC_DAMAGE_RESONANCE: i32 = 273;
/// SDE dgmAttributeTypes: shield_explosive_damage_resonance.
pub const ATTR_SHIELD_EXPLOSIVE_DAMAGE_RESONANCE: i32 = 272;
/// SDE dgmAttributeTypes: armor_em_damage_resonance.
pub const ATTR_ARMOR_EM_DAMAGE_RESONANCE: i32 = 267;
/// SDE dgmAttributeTypes: armor_thermal_damage_resonance.
pub const ATTR_ARMOR_THERMAL_DAMAGE_RESONANCE: i32 = 270;
/// SDE dgmAttributeTypes: armor_kinetic_damage_resonance.
pub const ATTR_ARMOR_KINETIC_DAMAGE_RESONANCE: i32 = 269;
/// SDE dgmAttributeTypes: armor_explosive_damage_resonance.
pub const ATTR_ARMOR_EXPLOSIVE_DAMAGE_RESONANCE: i32 = 268;
/// SDE dgmAttributeTypes: structure_em_damage_resonance.
pub const ATTR_STRUCTURE_EM_DAMAGE_RESONANCE: i32 = 113;
/// SDE dgmAttributeTypes: structure_thermal_damage_resonance.
pub const ATTR_STRUCTURE_THERMAL_DAMAGE_RESONANCE: i32 = 110;
/// SDE dgmAttributeTypes: structure_kinetic_damage_resonance.
pub const ATTR_STRUCTURE_KINETIC_DAMAGE_RESONANCE: i32 = 109;
/// SDE dgmAttributeTypes: structure_explosive_damage_resonance.
pub const ATTR_STRUCTURE_EXPLOSIVE_DAMAGE_RESONANCE: i32 = 111;
/// SDE dgmAttributeTypes: resistanceShiftAmount.
pub const ATTR_RESISTANCE_SHIFT_AMOUNT: i32 = 1849;
/// SDE dgmAttributeTypes: scan_resolution.
pub const ATTR_SCAN_RESOLUTION: i32 = 564;
/// SDE dgmAttributeTypes: max_target_range.
pub const ATTR_MAX_TARGET_RANGE: i32 = 76;
/// SDE dgmAttributeTypes: max_locked_targets.
pub const ATTR_MAX_LOCKED_TARGETS: i32 = 192;
/// SDE dgmAttributeTypes: aoe_cloud_size.
pub const ATTR_AOE_CLOUD_SIZE: i32 = 654;
/// SDE dgmAttributeTypes: aoeVelocity.
pub const ATTR_AOE_VELOCITY: i32 = 653;
/// SDE dgmAttributeTypes: aoeDamageReductionFactor.
pub const ATTR_AOE_DAMAGE_REDUCTION_FACTOR: i32 = 1353;
/// SDE dgmAttributeTypes: optimalSigRadius.
pub const ATTR_OPTIMAL_SIG_RADIUS: i32 = 620;
/// SDE dgmAttributeTypes: recharge_rate.
pub const ATTR_RECHARGE_RATE: i32 = 55;
/// SDE dgmAttributeTypes: capacitor_need.
pub const ATTR_CAPACITOR_NEED: i32 = 6;
/// SDE dgmAttributeTypes: shield_recharge_rate.
pub const ATTR_SHIELD_RECHARGE_RATE: i32 = 479;
/// Client dogma/const.py `attributeShieldUniformity`.
pub const ATTR_SHIELD_UNIFORMITY: i32 = 484;
/// SDE dgmAttributeTypes: reload_time.
pub const ATTR_RELOAD_TIME: i32 = 1795;
/// SDE dgmAttributeTypes: next_activation_time.
pub const ATTR_NEXT_ACTIVATION_TIME: i32 = 2729;
/// SDE dgmAttributeTypes: missile_damage_multiplier.
pub const ATTR_MISSILE_DAMAGE_MULTIPLIER: i32 = 212;
/// Client dogma/const.py: attributeMissileEntityVelocityMultiplier.
pub const ATTR_MISSILE_ENTITY_VELOCITY_MULTIPLIER: i32 = 645;
/// Client dogma/const.py: attributeMissileEntityFlightTimeMultiplier.
pub const ATTR_MISSILE_ENTITY_FLIGHT_TIME_MULTIPLIER: i32 = 646;
/// Client dogma/const.py: attributeMissileEntityAoeVelocityMultiplier.
pub const ATTR_MISSILE_ENTITY_AOE_VELOCITY_MULTIPLIER: i32 = 859;
/// Client dogma/const.py: attributeMissileEntityAoeCloudSizeMultiplier.
pub const ATTR_MISSILE_ENTITY_AOE_CLOUD_SIZE_MULTIPLIER: i32 = 858;
/// Client dogma/const.py: attributeTrackingSpeed.
pub const ATTR_TRACKING_SPEED: i32 = 160;
/// SDE dgmAttributeTypes: entity_fly_range.
pub const ATTR_ENTITY_FLY_RANGE: i32 = 416;
/// SDE dgmAttributeTypes: entity_attack_range.
pub const ATTR_ENTITY_ATTACK_RANGE: i32 = 247;
/// SDE dgmAttributeTypes: entity_missile_type.
pub const ATTR_ENTITY_MISSILE_TYPE: i32 = 507;
/// SDE dgmAttributeTypes: entity_kill_bounty.
pub const ATTR_ENTITY_KILL_BOUNTY: i32 = 481;
/// SDE dgmAttributeTypes: entity_shield_boost_amount.
pub const ATTR_ENTITY_SHIELD_BOOST_AMOUNT: i32 = 637;
/// SDE dgmAttributeTypes: entity_shield_boost_duration.
pub const ATTR_ENTITY_SHIELD_BOOST_DURATION: i32 = 636;
/// SDE dgmAttributeTypes: entity_armor_repair_amount.
pub const ATTR_ENTITY_ARMOR_REPAIR_AMOUNT: i32 = 631;
/// SDE dgmAttributeTypes: entity_armor_repair_duration.
pub const ATTR_ENTITY_ARMOR_REPAIR_DURATION: i32 = 630;
/// SDE dgmAttributeTypes: behavior_shield_booster_amount.
pub const ATTR_BEHAVIOR_SHIELD_BOOSTER_AMOUNT: i32 = 2723;
/// SDE dgmAttributeTypes: behavior_shield_booster_duration.
pub const ATTR_BEHAVIOR_SHIELD_BOOSTER_DURATION: i32 = 2725;
/// SDE dgmAttributeTypes: behavior_armor_repairer_amount.
pub const ATTR_BEHAVIOR_ARMOR_REPAIRER_AMOUNT: i32 = 2635;
/// SDE dgmAttributeTypes: behavior_armor_repairer_duration.
pub const ATTR_BEHAVIOR_ARMOR_REPAIRER_DURATION: i32 = 2633;
/// SDE dgmAttributeTypes: shield_bonus.
pub const ATTR_SHIELD_BONUS: i32 = 68;
/// SDE dgmAttributeTypes: armor_damage_amount.
pub const ATTR_ARMOR_DAMAGE_AMOUNT: i32 = 84;
/// SDE dgmAttributeTypes: structure_damage_amount.
pub const ATTR_STRUCTURE_DAMAGE_AMOUNT: i32 = 83;
/// SDE dgmAttributeTypes: charged_armor_damage_multiplier.
pub const ATTR_CHARGED_ARMOR_DAMAGE_MULTIPLIER: i32 = 1886;
/// SDE dgmAttributeTypes: remoteResistanceID; a source's nonzero value selects
/// the target attribute resisting its remote effect when the effect row
/// declares no resistanceAttributeID.
pub const ATTR_REMOTE_RESISTANCE_ID: i32 = 2138;
/// Client dogma.const attributeLowSlots.
pub const ATTR_LOW_SLOTS: i32 = 12;
/// Client dogma.const attributeMedSlots.
pub const ATTR_MED_SLOTS: i32 = 13;
/// Client dogma.const attributeHiSlots.
pub const ATTR_HI_SLOTS: i32 = 14;
/// Client dogma.const attributeRigSlots.
pub const ATTR_RIG_SLOTS: i32 = 1137;
/// Client dogma.const attributeHeatLow.
pub const ATTR_HEAT_LOW: i32 = 1177;
/// Client dogma.const attributeHeatMed.
pub const ATTR_HEAT_MED: i32 = 1176;
/// Client dogma.const attributeHeatHi.
pub const ATTR_HEAT_HI: i32 = 1175;
/// SDE dgmEffects: npcBehaviorRemoteArmorRepairer.
pub const EFFECT_NPC_BEHAVIOR_REMOTE_ARMOR: i32 = 6741;
/// SDE dgmEffects: npcBehaviorRemoteShieldBooster.
pub const EFFECT_NPC_BEHAVIOR_REMOTE_SHIELD: i32 = 6742;
/// SDE dgmEffects: npcBehaviorRemoteCapacitorTransmitter.
pub const EFFECT_NPC_BEHAVIOR_REMOTE_CAPACITOR: i32 = 12073;
/// SDE dgmEffects: npcBehaviorEnergyNeutralizer.
pub const EFFECT_NPC_BEHAVIOR_NEUTRALIZER: i32 = 6756;
/// SDE dgmEffects: npcBehaviorEnergyNosferatu.
pub const EFFECT_NPC_BEHAVIOR_NOSFERATU: i32 = 6882;
/// SDE dgmEffects: behaviorECM.
pub const EFFECT_NPC_BEHAVIOR_ECM: i32 = 6757;
/// SDE dgmEffects: npcBehaviorMicroWarpDrive.
pub const EFFECT_NPC_BEHAVIOR_MWD: i32 = 6864;
/// SDE dgmEffects: npcBehaviorMiningLaser.
pub const EFFECT_NPC_BEHAVIOR_MINING: i32 = 6901;
/// SDE dgmEffects: npcBehaviorSmartBomb.
pub const EFFECT_NPC_BEHAVIOR_SMARTBOMB: i32 = 7188;
/// SDE dgmEffects: npcBehaviorArmorRepairer.
pub const EFFECT_NPC_BEHAVIOR_ARMOR_REPAIR: i32 = 6884;
/// SDE dgmEffects: npcBehaviorShieldBooster.
pub const EFFECT_NPC_BEHAVIOR_SHIELD_BOOST: i32 = 6990;
/// SDE dgmEffects: npcBehaviorWebifier.
pub const EFFECT_NPC_BEHAVIOR_WEB: i32 = 6743;
/// SDE dgmEffects: npcBehaviorGuidanceDisruptor.
pub const EFFECT_NPC_BEHAVIOR_GUIDANCE_DISRUPTOR: i32 = 6746;
/// SDE dgmEffects: npcBehaviorTrackingDisruptor.
pub const EFFECT_NPC_BEHAVIOR_TRACKING_DISRUPTOR: i32 = 6747;
/// SDE dgmEffects: npcEntityTrackingDisruptor.
pub const EFFECT_NPC_ENTITY_TRACKING_DISRUPTOR: i32 = 6846;
/// SDE dgmEffects: behaviorWarpDisrupt.
pub const EFFECT_NPC_BEHAVIOR_WARP_DISRUPT: i32 = 6744;
/// SDE dgmEffects: behaviorWarpScramble.
pub const EFFECT_NPC_BEHAVIOR_WARP_SCRAMBLE: i32 = 6745;
/// SDE dgmEffects: behaviorTargetPainter.
pub const EFFECT_NPC_BEHAVIOR_PAINTER: i32 = 6754;
/// SDE dgmEffects: behaviorSensorDampener.
pub const EFFECT_NPC_BEHAVIOR_DAMP: i32 = 6755;
/// SDE dgmEffects: warpScrambleForEntity.
pub const EFFECT_NPC_WARP_SCRAMBLE: i32 = 563;
/// SDE dgmEffects: warpScrambleTargetMWDBlockActivationForEntity.
pub const EFFECT_NPC_WARP_SCRAMBLE_MWD: i32 = 5928;
/// SDE dgmEffects: warpDisruptSphere.
pub const EFFECT_WARP_DISRUPT_SPHERE: i32 = 3380;
/// SDE dgmEffects: entosisLink.
pub const EFFECT_ENTOSIS_LINK: i32 = 6063;
/// SDE dgmEffects: snowBallLaunching.
pub const EFFECT_SNOWBALL_LAUNCHING: i32 = 2413;
/// SDE dgmEffects: industrialItemCompression.
pub const EFFECT_INDUSTRIAL_ITEM_COMPRESSION: i32 = 8364;
/// SDE dgmEffects: cloneRespawnBay.
pub const EFFECT_CLONE_RESPAWN_BAY: i32 = 8093;
/// SDE dgmEffects: microJumpPortalDrive.
pub const EFFECT_MICRO_JUMP_PORTAL: i32 = 6208;
/// SDE dgmEffects: microJumpPortalDriveCapital.
pub const EFFECT_MICRO_JUMP_PORTAL_CAPITAL: i32 = 12126;
/// SDE dgmEffects: moduleBonusWarfareLinkArmor.
pub const EFFECT_COMMAND_BURST_ARMOR: i32 = 6732;
/// SDE dgmEffects: moduleBonusWarfareLinkShield.
pub const EFFECT_COMMAND_BURST_SHIELD: i32 = 6733;
/// SDE dgmEffects: moduleBonusWarfareLinkSkirmish.
pub const EFFECT_COMMAND_BURST_SKIRMISH: i32 = 6734;
/// SDE dgmEffects: moduleBonusWarfareLinkInfo.
pub const EFFECT_COMMAND_BURST_INFO: i32 = 6735;
/// SDE dgmEffects: moduleBonusWarfareLinkMining.
pub const EFFECT_COMMAND_BURST_MINING: i32 = 6736;
/// SDE dgmAttributeTypes: warfareBuff1ID..warfareBuff4ID, the dbuff collection
/// selectors carried by command-burst modules.
pub const ATTR_WARFARE_BUFF_IDS: [i32; 4] = [2468, 2470, 2472, 2536];
/// SDE dgmAttributeTypes: warfareBuff1Value..warfareBuff4Value, the collection
/// values paired with ATTR_WARFARE_BUFF_IDS.
pub const ATTR_WARFARE_BUFF_VALUES: [i32; 4] = [2469, 2471, 2473, 2537];
/// SDE dgmAttributeTypes: buffDuration, applied modifier duration.
pub const ATTR_BUFF_DURATION: i32 = 2535;
/// SDE dgmAttributeTypes: maxDirectionalScanRange.
pub const ATTR_MAX_DIRECTIONAL_SCAN_RANGE: i32 = 5796;
/// SDE dgmAttributeTypes: expeditionCommandBurstProbeStrengthBonusCharID.
pub const ATTR_EXPEDITION_COMMAND_BURST_PROBE_STRENGTH_BONUS: i32 = 6118;
/// SDE dgmAttributeTypes: expeditionCommandBurstProbeDeviationBonusCharID.
pub const ATTR_EXPEDITION_COMMAND_BURST_PROBE_DEVIATION_BONUS: i32 = 6119;
/// SDE dgmEffects: moduleTitanEffectGenerator.
pub const EFFECT_TITAN_EFFECT_GENERATOR: i32 = 6753;
/// SDE dgmEffects: siegeModeEffect.
pub const EFFECT_SIEGE_MODE: i32 = 4877;
/// SDE dgmEffects: triageMode.
pub const EFFECT_TRIAGE_MODE: i32 = 4839;
/// SDE dgmEffects: triageMode7.
pub const EFFECT_TRIAGE_MODE_7: i32 = 4893;
/// SDE dgmEffects: anchorDrop.
pub const EFFECT_ANCHOR_DROP: i32 = 649;
/// SDE dgmEffects: anchorLift.
pub const EFFECT_ANCHOR_LIFT: i32 = 650;
/// SDE dgmEffects: doomsdayAOEBubble.
pub const EFFECT_EXCLUDED_6482: i32 = 6482;
/// SDE dgmEffects: doomsdayAOEDamp.
pub const EFFECT_EXCLUDED_6481: i32 = 6481;
/// SDE dgmEffects: doomsdayAOEECM.
pub const EFFECT_EXCLUDED_6513: i32 = 6513;
/// SDE dgmEffects: doomsdayAOENeut.
pub const EFFECT_EXCLUDED_6477: i32 = 6477;
/// SDE dgmEffects: doomsdayAOEPaint.
pub const EFFECT_EXCLUDED_6478: i32 = 6478;
/// SDE dgmEffects: doomsdayAOETrack.
pub const EFFECT_EXCLUDED_6479: i32 = 6479;
/// SDE dgmEffects: doomsdayAOEWeb.
pub const EFFECT_EXCLUDED_6476: i32 = 6476;
/// SDE dgmEffects: doomsdayBeamDOT.
pub const EFFECT_DOOMSDAY_BEAM_DOT: i32 = 6472;
/// SDE dgmEffects: doomsdayConeDOT.
pub const EFFECT_DOOMSDAY_CONE_DOT: i32 = 6473;
/// SDE dgmEffects: doomsdayHOG.
pub const EFFECT_EXCLUDED_6474: i32 = 6474;
/// SDE dgmEffects: doomsdaySlash.
pub const EFFECT_DOOMSDAY_SLASH: i32 = 6201;
/// SDE dgmEffects: fighterAbilityAfterburner.
pub const EFFECT_EXCLUDED_6440: i32 = 6440;
/// SDE dgmEffects: fighterAbilityEvasiveManeuvers.
pub const EFFECT_EXCLUDED_6439: i32 = 6439;
/// SDE dgmEffects: fighterAbilityLaunchBomb.
pub const EFFECT_EXCLUDED_6485: i32 = 6485;
/// SDE dgmEffects: fighterAbilityMicroJumpDrive.
pub const EFFECT_EXCLUDED_6442: i32 = 6442;
/// SDE dgmEffects: fighterAbilityMicroWarpDrive.
pub const EFFECT_EXCLUDED_6441: i32 = 6441;
/// SDE dgmEffects: moduleBonusIndustrialInvulnerability.
pub const EFFECT_INDUSTRIAL_INVULNERABILITY: i32 = 6719;
/// SDE dgmEffects: fighterAbilityAttackM.
pub const EFFECT_EXCLUDED_6465: i32 = 6465;
/// SDE dgmEffects: fighterAbilityECM.
pub const EFFECT_EXCLUDED_6437: i32 = 6437;
/// SDE dgmEffects: fighterAbilityEnergyNeutralizer.
pub const EFFECT_EXCLUDED_6434: i32 = 6434;
/// SDE dgmEffects: fighterAbilityKamikaze.
pub const EFFECT_EXCLUDED_6554: i32 = 6554;
/// SDE dgmEffects: fighterAbilityMissiles.
pub const EFFECT_EXCLUDED_6431: i32 = 6431;
/// SDE dgmEffects: fighterAbilityStasisWebifier.
pub const EFFECT_EXCLUDED_6435: i32 = 6435;
/// SDE dgmEffects: fighterAbilityTackle.
pub const EFFECT_EXCLUDED_6464: i32 = 6464;
/// SDE dgmEffects: fighterAbilityWarpDisruption.
pub const EFFECT_EXCLUDED_6436: i32 = 6436;
/// SDE dgmEffects: superWeaponAmarr.
pub const EFFECT_SUPER_WEAPON_AMARR: i32 = 4489;
/// SDE dgmEffects: superWeaponCaldari.
pub const EFFECT_SUPER_WEAPON_CALDARI: i32 = 4490;
/// SDE dgmEffects: superWeaponGallente.
pub const EFFECT_SUPER_WEAPON_GALLENTE: i32 = 4491;
/// SDE dgmEffects: superWeaponMinmatar.
pub const EFFECT_SUPER_WEAPON_MINMATAR: i32 = 4492;
/// SDE dgmEffects: moduleBonusAssaultDamageControl.
pub const EFFECT_ASSAULT_DAMAGE_CONTROL: i32 = 7012;
/// SDE dgmEffects: emergencyHullEnergizer.
pub const EFFECT_EMERGENCY_HULL_ENERGIZER: i32 = 6484;
/// SDE dgmEffects: targetSpectrumBreakerBonus (signature radius suppressor).
pub const EFFECT_TARGET_SPECTRUM_BREAKER_BONUS: i32 = 8109;
/// SDE dgmEffects: interdictionNullifierBonus.
pub const EFFECT_INTERDICTION_NULLIFIER_BONUS: i32 = 8117;
// Superweapon dogma attributes (client `dogma/const.py` attribute* rows).
/// SDE dgmAttributeTypes: disallowInEmpireSpace.
pub const ATTR_DISALLOW_IN_EMPIRE_SPACE: i32 = 1074;
/// SDE dgmAttributeTypes: damageDelayDuration.
pub const ATTR_DAMAGE_DELAY_DURATION: i32 = 1839;
/// SDE dgmAttributeTypes: doomsdayEnergyNeutRadius.
pub const ATTR_DOOMSDAY_ENERGY_NEUT_RADIUS: i32 = 2259;
/// SDE dgmAttributeTypes: doomsdayEnergyNeutAmount.
pub const ATTR_DOOMSDAY_ENERGY_NEUT_AMOUNT: i32 = 2260;
/// SDE dgmAttributeTypes: doomsdayEnergyNeutSignatureRadius.
pub const ATTR_DOOMSDAY_ENERGY_NEUT_SIGNATURE_RADIUS: i32 = 2261;
/// SDE dgmAttributeTypes: doomsdayWarningDuration.
pub const ATTR_DOOMSDAY_WARNING_DURATION: i32 = 2262;
/// SDE dgmAttributeTypes: doomsdayDamageRadius.
pub const ATTR_DOOMSDAY_DAMAGE_RADIUS: i32 = 2263;
/// SDE dgmAttributeTypes: doomsdayDamageDuration.
pub const ATTR_DOOMSDAY_DAMAGE_DURATION: i32 = 2264;
/// SDE dgmAttributeTypes: doomsdayDamageCycleTime.
pub const ATTR_DOOMSDAY_DAMAGE_CYCLE_TIME: i32 = 2265;
/// SDE dgmAttributeTypes: doomsdayAOERange.
pub const ATTR_DOOMSDAY_AOE_RANGE: i32 = 2279;
/// SDE dgmAttributeTypes: doomsdayAOEDuration.
pub const ATTR_DOOMSDAY_AOE_DURATION: i32 = 2280;
/// SDE dgmAttributeTypes: doomsdayAOESignatureRadius.
pub const ATTR_DOOMSDAY_AOE_SIGNATURE_RADIUS: i32 = 2281;
/// SDE dgmAttributeTypes: doomsdayNoJumpOrCloakDuration.
pub const ATTR_DOOMSDAY_NO_JUMP_OR_CLOAK_DURATION: i32 = 2427;
/// SDE dgmAttributeTypes: doomsdayImmobilityDuration.
pub const ATTR_DOOMSDAY_IMMOBILITY_DURATION: i32 = 2428;
/// SDE dgmAttributeTypes: doomsdayEnergyNeutResistanceID.
pub const ATTR_DOOMSDAY_ENERGY_NEUT_RESISTANCE_ID: i32 = 2609;
pub mod recloner; pub mod disruptive_lance; pub mod hostile_area;
