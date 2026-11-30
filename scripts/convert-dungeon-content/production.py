#!/usr/bin/env python3
"""Build the deployment mod from a retained projection and explicit author rules.

Only data is read from the exported-record archive and author packs. The
existing-server policy is an explicit publication choice, never a runtime fallback.
"""
import argparse
import collections
import copy
import hashlib
import importlib.util
import json
import math
from pathlib import Path
import shutil
import sys
import zipfile

sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("dungeon_projection", Path(__file__).parents[1] / "convert-dungeon-content.py")
projection = importlib.util.module_from_spec(spec)
spec.loader.exec_module(projection)

FACTIONS = {"angels": "Angel Cartel", "blood": "Blood Raiders", "guristas": "Guristas", "sanshas": "Sansha's Nation", "serpentis": "Serpentis", "rogue_drones": "Rogue Drone"}
HULLS = {"frigate": "Frigate", "destroyer": "Destroyer", "cruiser": "Cruiser", "battlecruiser": "BattleCruiser", "battleship": "Battleship"}


def object_definition(object_id, type_id, offset, radius, role="scenery", quantity=1, distribution=None):
    return {"id": object_id, "type_id": type_id, "offset": offset, "radius": radius,
            "role": role, "quantity": quantity, "distribution": distribution}


def spawn_definition(offset, type_id=None, groups=(), configured=False):
    return {"offset": offset, "type_id": type_id, "group_names": list(groups),
            "distance": [0.0, 0.0], "vertical": 0.3,
            "configured_distance": configured, "candidates": []}


def selection(row=None):
    row = row or {}
    return {"security": row.get("security", [-2.0, 2.0]), "classes": row.get("classes", []),
            "difficulty": row.get("difficulty", [-1, 100]), "type_names": row.get("types", []),
            "group_names": row.get("groups", []), "ore_variants": row.get("ore_variants", False),
            "published": row.get("published", True), "container": row.get("container"), "candidates": []}


def inherited(metadata, rules, identity):
    dungeon_id = metadata["dungeonID"]
    archetype = metadata.get("archetypeID")
    faction = str(metadata.get("factionID"))
    difficulty = metadata.get("difficulty", 1)
    room = {"id": 1, "arrival": [0.0, 0.0, 0.0], "restricted": False,
            "bounds": [[0.0, 0.0, 0.0], [0.0, 0.0, 0.0]], "objects": [], "gates": []}
    site = {"id": dungeon_id, "provenance": "existing_server_authoring",
            "source_digest": identity, "entry": 1, "rooms": [room], "waves": [],
            "completion": "encounters", "loot_groups": [], "loot_values": rules["loot_values"]}
    if archetype in (27, 28, 30):
        family = {27: "ore", 28: "ice", 30: "gas"}[archetype]
        placement = rules["resource_placement"][family]
        selections = []
        for row in rules["resource_selections"][family]:
            row = copy.deepcopy(row)
            # The inherited null band includes zero; intermediate bands are
            # open at their upper edge, exactly as the previous server policy.
            lo, hi = row["security"]
            if lo == 0.0:
                lo = math.nextafter(lo, math.inf)
            if hi in (0.45, 0.7):
                hi = math.nextafter(hi, -math.inf)
            row["security"] = [lo, hi]
            row["ore_variants"] = family == "ore"
            selections.append(selection(row))
        distribution = {"copies": [1, 1], "distance": placement["distance"],
                        "vertical": rules["resource_vertical"], "quantity": [1.0, 1.0],
                        "quantity_is_volume": family != "ice", "radius_base": placement["radius_base"],
                        "radius_volume_scale": placement["radius_scale"],
                        "radius_limits": rules["resource_radius_limits"],
                        "minimum_unit_volume": rules["minimum_unit_volume"],
                        "configuration": family, "selections": selections}
        room["objects"].append(object_definition(1, None, [0.0, 0.0, 0.0], 1.0, "resource", 0, distribution))
        site["completion"] = "resources"
    elif archetype in (44, 45):
        relic = archetype == 44
        kind = "relic" if relic else "data"
        prefix = rules["container_prefixes"].get(faction, rules["container_default_prefix"])
        sleeper = prefix == rules["container_default_prefix"]
        selections = [selection({"difficulty": [tier, tier], "published": False,
                                "container": {"prefix": prefix, "skill": rules["container_skills"][kind],
                                              "maximum_tier": tier + 1, "allow_name_contains": sleeper,
                                              "group": rules["container_group"]}}) for tier in range(1, 5)]
        distribution = {"copies": rules["container_copies"], "distance": rules["container_distance"],
                        "vertical": rules["container_vertical"], "quantity": [1.0, 1.0],
                        "quantity_is_volume": False, "radius_base": [0.0, 0.0],
                        "radius_volume_scale": 0.0, "radius_limits": [0.0, 0.0],
                        "minimum_unit_volume": rules["minimum_unit_volume"],
                        "configuration": None, "selections": selections}
        room["objects"].append(object_definition(1, None, [0.0, 0.0, 0.0], rules["container_radius"], "container", 1, distribution))
        site["completion"] = "containers"
        site["loot_groups"] = rules["loot_groups"][("sleeper_" if sleeper else "") + kind]
    else:
        classes = rules["npc_classes"][max(0, min(difficulty - 1, len(rules["npc_classes"]) - 1))]
        groups = []
        if faction == "500021":
            tier = 0 if difficulty <= 2 else 1 if difficulty <= 4 else 2
            sleeper_groups = rules["sleeper_tiers"][tier]
            groups = [sleeper_groups[0 if hull in ("Frigate", "Destroyer") else 1 if hull in ("Cruiser", "BattleCruiser") else 2] for hull in classes]
        else:
            prefix = rules["npc_prefixes"].get(faction, rules["npc_default_prefix"])
            groups = [prefix + " " + hull for hull in classes]
        site["waves"] = [{"key": "defenders", "room": 1, "trigger": "room", "prerequisites": [], "delay_seconds": 0,
                          "chance": 1.0, "spawns": [spawn_definition([0.0, 0.0, 0.0], groups=[group],
                            configured=True) for group in groups]}]
    return site


def room_key(value):
    if isinstance(value, int):
        return value
    return int(str(value).split(":")[-1])


def native(row, tables, rules, runtime_types, reference, pools, normalizations):
    raw = row["raw"]
    dungeon_id = row["dungeon_id"]
    geometry = row["geometry"]
    if geometry is None:
        raise ValueError(f"definition {dungeon_id} has no entry geometry")
    # Prefer a retained encounter authoring record over metadata-only overlays.
    definitions = row["author_definitions"]
    authors = [(definition, key, value) for definition in definitions for key, value in definition["template"].items() if key.endswith("Authoring")]
    if len(authors) > 1:
        raise ValueError(f"definition {dungeon_id} has competing encounter policies")
    template = authors[0][2] if authors else definitions[0]["template"]
    hints, repairs = projection.normalize_researched_chances(template)
    if repairs:
        normalizations[dungeon_id] = repairs
    objects = {obj["objectID"]: obj for room in raw["rooms"].values() for obj in room.get("objects", {}).values()}
    positions = {obj["object_id"]: obj["offset_m"] for room in geometry["rooms"] for obj in room["objects"]}
    gates = template.get("siteSceneProfile", {}).get("gateProfiles", [])
    gate_ids = {int(gate.get("id", gate.get("objectID", 0))) for gate in gates}
    container_ids = set()
    container_hints = hints.get("containers", [])
    if isinstance(container_hints, dict):
        container_ids.update(map(int, container_hints.get("selectedObjectIDs", container_hints.get("overrides", {}))))
    else:
        container_ids.update(int(value.get("id", value.get("objectID", 0))) for value in container_hints)
    if any(definition["template"].get("nativePirateBinding") for definition in definitions):
        container_ids.update(object_id for object_id, obj in objects.items() if tables["types"][obj["typeID"]]["groupID"] in (306, 1207))
    site_family = template.get("siteFamily", definitions[0]["template"].get("siteFamily"))
    completion_mode = hints.get("completion", {}).get("objectiveMode")
    completion = "containers" if completion_mode == "hack_containers" or site_family in ("data", "relic") else "resources" if site_family in ("ore", "ice", "gas") else "encounters"
    relic = site_family == "relic" or row["runtime_metadata"].get("archetypeID") == 44
    sleeper = raw.get("factionID") == 500021
    site = {"id": dungeon_id, "provenance": "exported_layout_with_retained_author_policy",
            "source_digest": hashlib.sha256(projection.canonical(definitions).encode()).hexdigest(),
            "entry": geometry["entry_room_id"], "rooms": [], "waves": [], "completion": completion,
            "loot_groups": rules["loot_groups"][("sleeper_" if sleeper else "") + ("relic" if relic else "data")],
            "loot_values": rules["loot_values"]}
    restricted = any(definition["template"].get("spawnFamilyKey") == "ded_rated" for definition in definitions)
    restricted = restricted or any("allowedShipsList" in connection for connection in raw.get("connections", []))
    for projected_room in geometry["rooms"]:
        room_id = projected_room["room_id"]
        source_room = raw["rooms"][str(room_id)]
        # A room's authored grid origin is independent of its first prop.
        entry_obj = objects[geometry["entry_object_id"]]
        entry_room = raw["rooms"][str(geometry["entry_room_id"])]
        arrival = [(source_room.get(axis, 0) - entry_room.get(axis, 0)) * projection.GRID_METRES - entry_obj["position"][i] for i, axis in enumerate(projection.AXES)]
        if room_id == site["entry"]:
            arrival = [0.0, 0.0, 0.0]
        room = {"id": room_id, "arrival": arrival, "restricted": restricted,
                "bounds": [arrival[:], arrival[:]], "objects": [], "gates": []}
        for projected_object in projected_room["objects"]:
            object_id = projected_object["object_id"]
            obj = objects[object_id]
            type_id = obj["typeID"]
            source_type = tables["types"][type_id]
            source_group = tables["groups"][source_type["groupID"]]
            role = projection.object_role(raw, object_id, obj, source_type, source_group, tables["localization_fsd_en-us"])
            if object_id in gate_ids or role in ("entry", "controller", "spawn_anchor", "weather", "sentry_gun"):
                continue
            if object_id in container_ids:
                role = "container"
            elif role == "mining_rock":
                role = "resource"
            else:
                role = "scenery"
            ty = runtime_types[type_id]
            radius = float(ty["radius"] or rules["container_radius"])
            quantity = int(obj.get("radius", 0)) if role == "resource" else 1
            if role == "resource" and quantity <= 0:
                quantity = reference["resource_quantity_when_uncaptured"]
            room["objects"].append(object_definition(object_id, type_id, positions[object_id], max(radius, 1.0), role, quantity))
        site["rooms"].append(room)
    by_room = {room["id"]: room for room in site["rooms"]}
    for gate in gates:
        object_id = int(gate.get("id", gate.get("objectID", 0)))
        obj = objects[object_id]
        policy = gate.get("policy", gate)
        destination = room_key(policy.get("destinationRoomID", policy.get("destinationRoomKey")))
        connection = next((connection for connection in raw.get("connections", []) if connection.get("fromObjectID") == object_id), {})
        allowed = resolve_typelist(connection.get("allowedShipsList"), tables, runtime_types)
        denied = resolve_typelist(connection.get("disallowedFittedTypeList", connection.get("disallowedFittedTypesList")), tables, runtime_types)
        radius = float(runtime_types[obj["typeID"]]["radius"] or 1.0)
        by_room[obj["roomID"]]["gates"].append({"object": object_definition(object_id, obj["typeID"], positions[object_id], radius),
            "destination": destination, "range": reference["gate_activation_range_m"], "allowed_types": allowed, "denied_fitted_types": denied,
            "allowed_races": connection.get("allowedShipRaces", []), "requires_clear": policy.get("initialState") == "locked"})
        by_room[obj["roomID"]]["gates"][-1]["denied_ship_groups"] = reference["gate_default_denied_groups"]
    unbound_gates = {connection["fromObjectID"] for connection in raw.get("connections", [])} - gate_ids
    if unbound_gates:
        raise ValueError(f"definition {dungeon_id} has gates without retained routes {sorted(unbound_gates)}")
    for encounter in hints.get("encounters", []):
        trigger = {"on_load": "room", "on_room_active": "room", "wave_cleared": "cleared",
                   "battleships_destroyed": "battleships_destroyed", "container_hacked": "container_hacked",
                   "visible_countdown": "countdown"}[encounter["trigger"]]
        spawns = []
        for spawn in encounter.get("spawnEntries", []):
            if "$combatNative" in spawn:
                obj = objects[int(spawn["id"])]
                spawns.append(spawn_definition(positions[obj["objectID"]], type_id=obj["typeID"]))
                continue
            offset = spawn.get("positionOffset", {})
            offset = projection.anchor_offset(offset, positions) if any(key.startswith("$") for key in offset) else projection.position(offset)
            type_id = spawn.get("typeID")
            groups = []
            if type_id is None:
                faction = spawn["factionKey"]
                hull = spawn["hullClass"]
                if faction == "sleepers":
                    tier = "Emergent" if hull in ("frigate", "destroyer") else "Awakened" if hull in ("cruiser", "battlecruiser") else "Sleepless"
                    groups = [f"Deadspace Sleeper {tier} {role}" for role in ("Sentinel", "Defender", "Patroller")]
                else:
                    prefix = "Deadspace" if faction == "rogue_drones" and not spawn.get("commander") else "Asteroid"
                    groups = [f"{prefix} {FACTIONS[faction]} {'Commander ' if spawn.get('commander') else ''}{HULLS[hull]}"]
            spawns.append(spawn_definition(offset, type_id, groups))
        placement = None
        if not spawns:
            candidates = pools(encounter["spawnQuery"])
            amount = int(encounter["amount"])
            room_id = room_key(encounter.get("roomKey") or site["entry"])
            center = by_room[room_id]["arrival"]
            placement = {**reference["procedural_encounter"], "wave_index": max(1, int(encounter.get("waveIndex", 1))),
                         "total_plans": max(1, len(hints["encounters"]))}
            recipe = reference["procedural_npc"]
            for index in range(amount):
                spacing = min(recipe["maximum_spacing"], index * recipe["spacing"])
                spawn = spawn_definition(center)
                spawn["candidates"] = [{"type_id": type_id,
                    "distance": [base + spacing - recipe["spread"], base + spacing + recipe["spread"]],
                    "minimum_distance": recipe["minimum_distance"]} for type_id, base in candidates]
                spawn["vertical"] = 1.0
                spawns.append(spawn)
        prerequisites = encounter.get("prerequisiteKeys") or ([encounter["prerequisiteKey"]] if encounter.get("prerequisiteKey") else [])
        if not prerequisites and trigger in ("cleared", "battleships_destroyed"):
            prior = [plan for plan in hints["encounters"] if plan.get("waveIndex", 1) < encounter.get("waveIndex", 1)]
            if prior:
                latest = max(plan.get("waveIndex", 1) for plan in prior)
                prerequisites = sorted(plan["key"] for plan in prior if plan.get("waveIndex", 1) == latest)
        site["waves"].append({"key": encounter["key"], "room": room_key(encounter.get("roomKey") or site["entry"]),
                              "trigger": trigger, "prerequisites": prerequisites, "delay_seconds": encounter.get("countdownSeconds") or 0,
                              "chance": encounter.get("spawnChance") if encounter.get("spawnChance") is not None else 1.0,
                              "placement": placement, "spawns": spawns})
    for room in site["rooms"]:
        points = [(obj["offset"], obj["radius"]) for obj in room["objects"]]
        points.extend((gate["object"]["offset"], gate["object"]["radius"]) for gate in room["gates"])
        points.extend((spawn["offset"], float(runtime_types[spawn["type_id"]]["radius"] or 1.0) if spawn["type_id"] else 1.0)
                      for wave in site["waves"] if wave["room"] == room["id"] for spawn in wave["spawns"])
        points.append((room["arrival"], 1.0))
        room["bounds"] = [[min(point[axis] - radius for point, radius in points) for axis in range(3)],
                          [max(point[axis] + radius for point, radius in points) for axis in range(3)]]
    return site


def resolve_typelist(list_id, tables, runtime_types):
    if list_id is None:
        return []
    rule = tables["typelist"][list_id]
    result = []
    for type_id, row in runtime_types.items():
        group, category = int(row["group_id"] or 0), int(row["category_id"] or 0)
        if (type_id in rule.get("includedTypeIDs", []) or group in rule.get("includedGroupIDs", []) or category in rule.get("includedCategoryIDs", [])) and not (
                type_id in rule.get("excludedTypeIDs", []) or group in rule.get("excludedGroupIDs", []) or category in rule.get("excludedCategoryIDs", [])):
            result.append(type_id)
    if not result:
        raise ValueError(f"empty current-runtime gate typelist {list_id}")
    return sorted(result)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--projection", required=True, type=Path)
    parser.add_argument("--records", required=True, type=Path)
    parser.add_argument("--runtime-exports", required=True, type=Path)
    parser.add_argument("--policy-source", required=True, type=Path)
    parser.add_argument("--npc-pools", required=True, type=Path)
    parser.add_argument("--npc-profiles", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    report = json.loads((args.projection / "compatibility.json").read_bytes())
    if projection.digest(args.records) != report["source_archive_sha256"]:
        raise ValueError("record archive differs from projection")
    for file, key in [("dungeons.jsonl", "dungeons_sha256"), ("runtime-definitions.jsonl", "runtime_definitions_sha256"), ("coverage-gaps.json", "coverage_gaps_sha256")]:
        if projection.digest(args.projection / file) != report[key]:
            raise ValueError(f"projection digest mismatch: {file}")
    rules_path = args.policy_source / "existing_server.json"
    rules = json.loads(rules_path.read_bytes())
    reference = json.loads((args.policy_source / "reference_policy.json").read_bytes())
    gap_ids = {row["dungeon_id"] for row in json.loads((args.projection / "coverage-gaps.json").read_bytes())["definitions"]}
    runtime_types = {int(row["type_id"]): row for row in projection.copy_rows(args.runtime_exports / "sde" / "inv_types.sql.gz")}
    runtime_factions = {int(row["faction_id"]): row for row in projection.copy_rows(args.runtime_exports / "sde" / "chr_factions.sql.gz")}
    runtime_groups = {int(row["group_id"]): row for row in projection.copy_rows(args.runtime_exports / "sde" / "inv_groups.sql.gz")}
    profiles = {row["profileID"]: {"type_id": row.get("sourceTypeID"),
                "distance": row.get("spawnDistanceMeters", reference["procedural_npc"]["default_distance"])}
                for row in json.loads(args.npc_profiles.read_bytes())["rows"]}
    source_pools = {row["spawnPoolID"]: row for row in json.loads(args.npc_pools.read_bytes())["npcSpawnPools"]}
    npc_groups = collections.defaultdict(list)
    for type_id, ty in runtime_types.items():
        if ty["category_id"] == "11":
            npc_groups[runtime_groups[int(ty["group_id"])]["name"]].append(type_id)

    def pools(query):
        if query in profiles:
            members = [(query, 1)]
        else:
            members = source_pools[query]["members"]
        candidates = []
        for profile, weight in members:
            type_id = profiles[profile]["type_id"]
            if type(weight) is not int or weight < 0:
                raise ValueError(f"pool {query} has non-integral or negative author weight")
            if type_id not in runtime_types or runtime_types[type_id]["category_id"] != "11":
                raise ValueError(f"pool {query} profile {profile} incompatible runtime type {type_id}")
            raw_distance = profiles[profile]["distance"]
            try:
                distance = float(0 if raw_distance is None or raw_distance == "" else raw_distance)
            except (TypeError, ValueError, OverflowError):
                distance = reference["procedural_npc"]["default_distance"]
            if not math.isfinite(distance):
                distance = reference["procedural_npc"]["default_distance"]
            distance = max(reference["procedural_npc"]["minimum_distance"], distance)
            candidates.extend([(type_id, distance)] * weight)
        if not candidates:
            raise ValueError(f"pool {query} has no positive-weight members")
        return candidates

    metadata = {row["dungeon_id"]: row["metadata"] for line in (args.projection / "runtime-definitions.jsonl").open() if (row := json.loads(line))}
    required = set(report["generation_candidate_ids"]) | set(report["existing_dungeon_ids"])
    tables = {}
    with zipfile.ZipFile(args.records) as archive:
        prefix = next(name.rsplit("/", 1)[0] + "/" for name in archive.namelist() if name.endswith("/dungeons.jsonl"))
        for name in ("types", "groups", "localization_fsd_en-us", "typelist"):
            tables[name] = dict(projection.json_records(archive, prefix + name + ".jsonl"))
    sites = {}
    normalizations = {}
    for dungeon_id in sorted(gap_ids):
        sites[dungeon_id] = inherited(metadata[dungeon_id], rules, projection.digest(rules_path))
    for line in (args.projection / "dungeons.jsonl").open():
        row = json.loads(line)
        if row["dungeon_id"] in required - gap_ids:
            sites[row["dungeon_id"]] = native(row, tables, rules, runtime_types, reference, pools, normalizations)
    if set(sites) != required:
        raise ValueError("published definition coverage differs from required IDs")
    for dungeon_id, site in sites.items():
        site["loot_stacks"] = rules["loot_stacks"]
        site["loot_factor"] = rules["loot_factor"]
        site["loot_quantity_limit"] = rules["loot_quantity_limit"]
        site["npc_corporation"] = int(runtime_factions.get(metadata[dungeon_id].get("factionID"), {}).get("corporation_id") or rules["npc_default_corporation"])
        site["notes"] = ["Existing-server geometry, NPC/resource/container and completion policy; not exported retail geometry."] if dungeon_id in gap_ids else [
            "Exported room geometry; NPC composition, gate unlock and completion are retained researched/reconstructed author policy.",
            "Uncaptured asteroid quantities use the reference author's explicit reconstructed minimum, not an inferred client quantity."]
        if dungeon_id in reference["known_pool_label_mismatch_ids"]:
            site["notes"].append("Known retained author difference: Sleeper label, but npc_deadspace_hostiles cross-pirate pool; no faction or wormhole-class filter. Not retail Sleeper composition or timing.")
        for wave in site["waves"]:
            for spawn in wave["spawns"]:
                candidates = [spawn["type_id"]] if spawn["type_id"] is not None else [
                    choice["type_id"] for choice in spawn["candidates"]] or [
                    type_id for group in spawn["group_names"] for type_id in npc_groups[group]]
                if not candidates or any(type_id not in runtime_types or runtime_types[type_id]["category_id"] != "11" for type_id in candidates):
                    raise ValueError(f"definition {dungeon_id} wave {wave['key']} incompatible NPC selector {spawn['group_names']}")
    payload = {"version": "", "source_build": report["source_build"], "runtime_build": report["runtime_build"],
               "source_digest": report["source_archive_sha256"], "required_ids": sorted(required), "sites": sites}
    version = "infinity-exploration-v1/" + hashlib.sha256(projection.canonical(payload).encode()).hexdigest()
    payload["version"] = version
    args.output.mkdir(parents=True, exist_ok=False)
    data = args.output / "content" / "exploration_dungeons" / "data"
    data.mkdir(parents=True)
    (data / "policy.json").write_text(projection.canonical(payload) + "\n", encoding="utf-8")
    shutil.copyfile(args.policy_source / "policy.lua", data.parent / "policy.lua")
    registration = (args.policy_source / "registration.lua").read_text().replace("CONTENT_VERSION", version)
    (args.output / "exploration_dungeons.lua").write_text(registration)
    (args.output / "publication.json").write_text(projection.canonical({"version": version, "required_definitions": len(required),
        "existing_server_authoring": sorted(gap_ids), "exported_layout_authoring": sorted(required - gap_ids),
        "normalized_commander_chains": [{"dungeon_id": key, "waves": value} for key, value in sorted(normalizations.items())],
        "policy_sha256": projection.digest(data / "policy.json"), "archive_sha256": report["source_archive_sha256"],
        "existing_server_rules_sha256": projection.digest(rules_path),
        "npc_pools_sha256": projection.digest(args.npc_pools), "npc_profiles_sha256": projection.digest(args.npc_profiles),
        "npc_pools_input": str(args.npc_pools), "npc_profiles_input": str(args.npc_profiles),
        "source_claim": "Exported client record archive with resource-manifest declarations; original client binaries unavailable for independent host reproduction."}) + "\n")
    print(projection.canonical({"version": version, "definitions": len(sites), "existing_server": len(gap_ids), "native_layout": len(required - gap_ids)}))


if __name__ == "__main__":
    main()
