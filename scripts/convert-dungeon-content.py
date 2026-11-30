#!/usr/bin/env python3
"""Project dungeon layout data without importing or executing source-project code.

Inputs are an extracted-record ZIP, authored JSON packs and the runtime dataset's
checked-in gzip COPY exports (read as data; no SQL connection or execution).
Every layout and every selected author definition is retained. Incompatibilities
produce a nonzero exit and a machine-readable report, never a filtered catalogue.
The generated directory is deployment input, not repository source.
"""

import argparse
import collections
import decimal
import gzip
import hashlib
import json
import math
from pathlib import Path
import re
import sys
import zipfile

# Carbon grid edge in metres. Object and room coordinates belong to content,
# not the persistent item-ID namespace.
GRID_METRES = 31_457_280
SOURCE_BUILD = 3724492
SCHEMA = "infinity.exploration-dungeons.input.v1"
AXES = ("x", "y", "z")


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def canonical(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True,
                      separators=(",", ":"), allow_nan=False)


def copy_text(value):
    """Decode COPY text escaping, not SQL syntax or Python escape sequences."""
    if value == r"\N":
        return None
    escapes = {"b": "\b", "f": "\f", "n": "\n", "r": "\r", "t": "\t", "v": "\v"}
    return re.sub(r"\\([0-7]{1,3}|x[0-9a-fA-F]{1,2}|.)",
                  lambda m: chr(int(m[1], 8)) if m[1][0] in "01234567"
                  else chr(int(m[1][1:], 16)) if m[1].startswith("x") and len(m[1]) > 1
                  else escapes.get(m[1], m[1]), value)


def copy_rows(path):
    columns = None
    with gzip.open(path, "rt", encoding="utf-8") as stream:
        for line in stream:
            if columns is None:
                match = re.fullmatch(r"COPY [\w.]+ \(([^)]+)\) FROM stdin;\n?", line)
                if match:
                    columns = match[1].split(", ")
                continue
            if line.rstrip("\n") == r"\.":
                return
            fields = line.rstrip("\n").split("\t")
            if len(fields) != len(columns):
                raise ValueError(f"malformed COPY data: {path.name}")
            yield dict(zip(columns, map(copy_text, fields)))
    raise ValueError(f"incomplete COPY export: {path.name}")


def json_records(archive, member):
    with archive.open(member) as stream:
        for line in stream:
            row = json.loads(line)
            yield int(row.get("_key", row.get("dungeonID"))), row


def position(value):
    if isinstance(value, dict):
        value = [value.get(axis, 0) for axis in AXES]
    if not isinstance(value, list) or len(value) != len(AXES):
        raise ValueError("expected three-dimensional position")
    result = [float(component) for component in value]
    if not all(math.isfinite(component) for component in result):
        raise ValueError("non-finite position")
    return result


def layout(dungeon):
    rooms = dungeon.get("rooms", {})
    objects = {}
    for key, room in rooms.items():
        room_id = int(room.get("roomID", key))
        for object_key, obj in room.get("objects", {}).items():
            object_id = int(obj.get("objectID", object_key))
            if object_id in objects:
                raise ValueError(f"duplicate local object {object_id}")
            objects[object_id] = (room_id, obj)
    entry_id = dungeon.get("entryObjectID")
    if entry_id not in objects:
        return None, objects
    entry_room, entry = objects[entry_id]
    entry_grid = position(rooms[str(entry_room)])
    entry_local = position(entry["position"])
    result = []
    for key, room in sorted(rooms.items(), key=lambda pair: int(pair[0])):
        room_id = int(room.get("roomID", key))
        grid = position(room)
        projected = []
        for object_key, obj in sorted(room.get("objects", {}).items(), key=lambda pair: int(pair[0])):
            local = position(obj["position"])
            offset = [local[i] + (grid[i] - entry_grid[i]) * GRID_METRES - entry_local[i]
                      for i in range(len(AXES))]
            projected.append({"object_id": int(obj.get("objectID", object_key)),
                              "type_id": obj.get("typeID"), "offset_m": offset})
        result.append({"room_id": room_id, "objects": projected})
    return {"entry_room_id": entry_room, "entry_object_id": entry_id, "rooms": result}, objects


def anchor_offset(reference, projected):
    """Preserve the author's fixed-point and rounded-millimetre encodings."""
    match = re.fullmatch(r"client-entity:(\d+):\d+", str(reference.get("id", "")))
    if not match:
        raise ValueError("unknown anchor identity")
    base = projected[int(match[1])]
    result = []
    for i, axis in enumerate(AXES):
        if "deltaUnits" in reference:
            delta = reference["deltaUnits"][axis]
            if not isinstance(delta, int) or abs(delta) > (1 << 53) - 1:
                raise ValueError("invalid fixed-point delta")
            units = math.floor(base[i] * 100_000_000 + 0.5) + delta
            if abs(units) > (1 << 53) - 1:
                raise ValueError("fixed-point coordinate exceeds exact integer range")
            coordinate = units / 100_000_000
        elif "millimetreOffsets" in reference:
            delta = reference["millimetreOffsets"][axis]
            if delta is None:
                coordinate = base[i]
            else:
                if not isinstance(delta, str) or re.fullmatch(r"0|-?[1-9]\d{0,29}", delta) is None:
                    raise ValueError("invalid millimetre delta")
                # JS toFixed rounds the exact binary value at the decimal boundary.
                rounded = decimal.Decimal.from_float(base[i]).quantize(
                    decimal.Decimal("0.001"), rounding=decimal.ROUND_HALF_UP)
                units = int(rounded * 1000) + int(delta)
                coordinate = float(decimal.Decimal(units) / 1000)
                if decimal.Decimal(str(coordinate)).quantize(decimal.Decimal("0.001")) * 1000 != units:
                    raise ValueError("millimetre placement needs captured-coordinate override")
        else:
            coordinate = base[i]
        result.append(coordinate)
    return result


def version_key(version):
    parts = version.split(".")
    if len(parts) != 3 or any(not part.isdecimal() for part in parts):
        raise ValueError(f"unsupported pack version {version!r}")
    return tuple(map(int, parts))


def packs(root):
    """Select the latest declared version per identity, not a directory whitelist."""
    selected = {}
    identities = []
    for path in sorted(root.glob("*.json")):
        data = json.loads(path.read_bytes())
        manifest = data["manifest"]
        identity = {"id": manifest["id"], "version": manifest["version"],
                    "sha256": digest(path)}
        identities.append(identity)
        key = identity["id"]
        previous = selected.get(key)
        if previous is None or version_key(identity["version"]) > version_key(previous[0]["version"]):
            selected[key] = (identity, data)
        elif version_key(identity["version"]) == version_key(previous[0]["version"]):
            if identity["sha256"] != previous[0]["sha256"]:
                raise ValueError(f"conflicting same-version pack {key}")
    return selected, identities


def generation_candidates(dungeons, names):
    """Union the existing combat/mining/hack selectors, including hack fallbacks."""
    pirate_factions = (500010, 500011, 500012, 500019, 500020)
    sleepers = 500021
    selected = set()
    for dungeon_id, dungeon in dungeons.items():
        archetype = str(dungeon.get("archetypeID", ""))
        name = names.get(dungeon.get("dungeonNameID"), "")
        faction = dungeon.get("factionID")
        difficulty = dungeon.get("difficulty", 1)
        gated = any("allowedShipsList" in connection for connection in dungeon.get("connections", []))
        sleeper_name = name.removeprefix("Unsecured ")
        if archetype == "24" and "dungeonNameID" in dungeon:
            if faction in pirate_factions and 1 <= difficulty <= 5:
                selected.add(dungeon_id)
            elif faction == sleepers and 2 <= difficulty <= 5 and not gated and sleeper_name.startswith(
                    ("Perimeter", "Frontier", "Core", "Outpost Frontier", "Fortification Frontier", "Sleeper")):
                selected.add(dungeon_id)
        if "OLD" not in name and (
                (archetype == "27" and ("Deposit" in name or "Perimeter" in name))
                or (archetype == "28" and "Belt" in name)
                or (archetype == "30" and ("Reservoir" in name or name.endswith(" Nebula")))):
            selected.add(dungeon_id)
    for faction in (*pirate_factions, sleepers):
        for archetype, prefixes in (("44", ("Crumbling", "Decayed", "Ruined", "Forgotten")),
                                    ("45", ("Local", "Regional", "Central", "Unsecured"))):
            for prefix in prefixes:
                eligible, preferred, fallback = set(), set(), set()
                for dungeon_id, dungeon in dungeons.items():
                    if dungeon.get("factionID") != faction:
                        continue
                    kind = str(dungeon.get("archetypeID", ""))
                    name = names.get(dungeon.get("dungeonNameID"), "")
                    if kind == archetype and "dungeonNameID" in dungeon:
                        fallback.add(dungeon_id)
                    if kind in ("24", "44", "45") and name.startswith(prefix + " ") and ":" not in name:
                        eligible.add(dungeon_id)
                        if kind == archetype:
                            preferred.add(dungeon_id)
                selected.update(preferred or eligible or fallback)
    return selected


def object_role(dungeon, object_id, obj, source_type, source_group, source_names):
    """Apply the reference author's generic IR classification, not NPC composition."""
    category = source_group.get("categoryID")
    group = source_type.get("groupID")
    if object_id == dungeon.get("entryObjectID"):
        return "entry"
    if any(connection.get("fromObjectID") == object_id for connection in dungeon.get("connections", [])):
        return "gate"
    if category == 25:  # Inventory category Asteroid.
        return "mining_rock"
    tag = str(obj.get("groupTag", "")).lower()
    if any(token in tag for token in ("boombox", "dungeon logic", "logic", "trigger")):
        return "controller"
    name = source_names.get(source_type.get("typeNameID"), {}).get("text", "")
    if group == 4055 or re.match(r"invisible\b", name, re.I):  # Invisible Beacon.
        return "spawn_anchor"
    if group == 1882:  # Massive Environment.
        return "weather"
    if category == 11:  # Inventory category Entity.
        return "sentry_gun" if group == 383 else "structure"
    return "environment"


def author_consumers(definitions, role, object_id):
    """Report direct and collection references, without evaluating author code."""
    paths = []

    def visit(value, path):
        if isinstance(value, dict):
            native = next((value[key] for key in value if key.endswith("Native") and key.startswith("$")), None)
            identity = str(value.get("id", ""))
            direct = identity == str(object_id) or identity.startswith(f"client-entity:{object_id}:")
            collection = native == "collection" and identity == {
                "environment": "population.environmentProps", "structure": "population.environmentProps",
                "mining_rock": "population.miningRocks", "sentry_gun": "population.sentryGuns",
                "controller": "population.controllers", "weather": "population.weatherObjects",
            }.get(role)
            if direct or collection:
                paths.append(path)
            for key, nested in value.items():
                visit(nested, f"{path}.{key}")
        elif isinstance(value, list):
            for index, nested in enumerate(value):
                visit(nested, f"{path}[{index}]")

    for definition in definitions:
        for key, value in definition["template"].items():
            if key.endswith("Authoring"):
                # Raw content copies establish preservation, not runtime consumption.
                for field in ("populationHints", "siteSceneProfile"):
                    visit(value.get(field), f"{definition['pack']['id']}.{key}.{field}")
    return paths


def normalize_researched_chances(template):
    """Apply the retained author's legacy commander-chain normalization."""
    hints = template.get("populationHints", {})
    encounters = hints.get("encounters", [])
    if template.get("spawnFamilyKey") not in ("combat_anomaly", "drone_anomaly") or \
            hints.get("waveModel", {}).get("populationAuthority") != "researched":
        return hints, []

    def legacy(plan):
        provenance = plan.get("provenance", {})
        return plan.get("chanceGroup") is True and plan.get("wavePosition") == "chance" and \
            provenance.get("order") == "reconstructed_wave_order" and \
            provenance.get("trigger") == "reconstructed_previous_wave_cleared"

    chances = [(index, plan) for index, plan in enumerate(encounters) if legacy(plan)]
    regular = [plan for plan in encounters if not legacy(plan)]
    keys = {plan.get("key") for plan in regular}
    if not chances or not regular or not all(keys) or len(keys) != len(regular):
        return hints, []
    counts = {}
    for plan in encounters:
        counts[plan.get("key")] = counts.get(plan.get("key"), 0) + 1
    if not any(counts[plan.get("key")] > 1 or any(key not in counts for key in
            [plan.get("prerequisiteKey"), *(plan.get("prerequisiteKeys") or [])] if key)
            for _, plan in chances):
        return hints, []
    tail = max(enumerate(regular), key=lambda pair: (pair[1].get("waveIndex", 1), pair[0]))[1]
    first = max(plan.get("waveIndex") or 1 for plan in regular) + 1
    prerequisite = tail["key"]
    occupied, updated, repairs = set(counts), list(encounters), []
    for ordinal, (index, plan) in enumerate(chances):
        base = key = f"chance_wave_{ordinal + 1}"
        suffix = 2
        while key in occupied:
            key = f"{base}_{suffix}"
            suffix += 1
        occupied.add(key)
        updated[index] = {**plan, "key": key, "label": f"Wave {first + ordinal} (commander chance)",
                          "waveIndex": first + ordinal, "trigger": "wave_cleared",
                          "prerequisiteKey": prerequisite, "prerequisiteKeys": []}
        repairs.append({"previousKey": plan["key"], "key": key, "waveIndex": first + ordinal,
                        "prerequisiteKey": prerequisite, "regularKeyCollision": plan["key"] in keys})
        prerequisite = key
    return {**hints, "encounters": updated}, repairs


def convert(args):
    output = args.output.resolve()
    # A new directory is mandatory: failed conversions cannot corrupt a deployed pack.
    output.mkdir(parents=True, exist_ok=False)
    selected, identities = packs(args.packs)
    types_path = args.runtime_exports / "sde" / "inv_types.sql.gz"
    dungeon_path = args.runtime_exports / "sde_native" / "dungeons.sql.gz"
    build_path = args.runtime_exports / "sde" / "build_info.sql.gz"
    names_path = args.runtime_exports / "sde_native" / "localization_fsd_en_us.sql.gz"
    runtime_builds = list(copy_rows(build_path))
    if len(runtime_builds) != 1:
        raise ValueError("runtime dataset must have exactly one build identity")
    runtime_build = int(runtime_builds[0]["build_number"])
    runtime_types = {int(row["type_id"]): row for row in copy_rows(types_path)}
    runtime_dungeons = {int(row["key"]): json.loads(row["data"])
                        for row in copy_rows(dungeon_path)}
    names = {int(row["key"]): json.loads(row["data"]).get("text", "")
             for row in copy_rows(names_path)}
    candidates = generation_candidates(runtime_dungeons, names)
    existing = set()
    if args.existing_ids:
        existing_data = json.loads(args.existing_ids.read_bytes())
        if not isinstance(existing_data, list) or any(type(value) is not int or value <= 0 for value in existing_data):
            raise ValueError("existing dungeon IDs must be a JSON array of positive integers")
        existing = set(existing_data)
    baseline = candidates | existing
    authored = collections.defaultdict(list)
    for identity, pack in selected.values():
        for template_id, template in pack.get("payload", {}).get("dungeon", {}).get("templatesByID", {}).items():
            dungeon_id = template.get("sourceDungeonID")
            if dungeon_id is None and template_id.startswith("client-dungeon:"):
                dungeon_id = int(template_id.split(":")[1])
            authored[dungeon_id].append({"pack": identity, "template_id": template_id,
                                         "template": template})
    issues = []
    counts = collections.Counter()
    members = {}
    found = set()
    with zipfile.ZipFile(args.records) as archive, (output / "dungeons.jsonl").open("w", encoding="utf-8") as destination:
        names = [name for name in archive.namelist() if name.endswith("/dungeons.jsonl")]
        if len(names) != 1:
            raise ValueError("expected exactly one dungeon record dataset")
        member = names[0]
        # Compute the real uncompressed member digest, not an index's declaration.
        with archive.open(member) as stream:
            members[member.rsplit("/", 1)[-1]] = hashlib.file_digest(stream, "sha256").hexdigest()
        source_root = member.rsplit("/", 1)[0] + "/"
        source_tables = {}
        for table in ("types", "groups", "localization_fsd_en-us"):
            member_name = source_root + table + ".jsonl"
            with archive.open(member_name) as stream:
                members[table + ".jsonl"] = hashlib.file_digest(stream, "sha256").hexdigest()
            source_tables[table] = dict(json_records(archive, member_name))
        for dungeon_id, raw in json_records(archive, member):
            if dungeon_id in found:
                raise ValueError(f"duplicate dungeon {dungeon_id}")
            found.add(dungeon_id)
            counts["dungeons"] += 1
            geometry, objects = layout(raw)
            if geometry is None:
                issues.append({"dungeon_id": dungeon_id, "reason": "missing_entry_object",
                               "entry_object_id": raw.get("entryObjectID")})
            counts["rooms"] += len(raw.get("rooms", {}))
            counts["objects"] += len(objects)
            refs = {}
            definitions = authored.get(dungeon_id, [])
            for object_id, (room_id, obj) in objects.items():
                type_id = obj.get("typeID")
                source_type = source_tables["types"].get(type_id, {})
                source_group = source_tables["groups"].get(source_type.get("groupID"), {})
                role = object_role(raw, object_id, obj, source_type, source_group,
                                   source_tables["localization_fsd_en-us"])
                ty = runtime_types.get(type_id)
                context = {"dungeon_id": dungeon_id, "room_id": room_id,
                           "object_id": object_id, "type_id": type_id,
                           "source_group_id": source_type.get("groupID"),
                           "source_category_id": source_group.get("categoryID"),
                           "source_role": role}
                if ty is None:
                    context["author_consumer_paths"] = author_consumers(definitions, role, object_id)
                    issues.append({**context, "reason": "missing_runtime_type"})
                else:
                    refs[type_id] = {"group_id": int(ty["group_id"]) if ty["group_id"] is not None else None,
                                     "category_id": int(ty["category_id"]) if ty["category_id"] is not None else None}
                    if source_type and (refs[type_id]["group_id"] != source_type.get("groupID")
                                        or refs[type_id]["category_id"] != source_group.get("categoryID")):
                        context["author_consumer_paths"] = author_consumers(definitions, role, object_id)
                        issues.append({**context, "reason": "runtime_type_classification_changed",
                                       "runtime": refs[type_id]})
            resolved = []
            if geometry:
                projected = {obj["object_id"]: obj["offset_m"]
                             for room in geometry["rooms"] for obj in room["objects"]}
                for definition in definitions:
                    for key, author in definition["template"].items():
                        if not key.endswith("Authoring"):
                            continue
                        for encounter in author.get("populationHints", {}).get("encounters", []):
                            for spawn in encounter.get("spawnEntries", []):
                                reference = spawn.get("positionOffset", {})
                                if "$combatNative" not in reference:
                                    continue
                                if reference["$combatNative"] != "anchorPosition":
                                    issues.append({"dungeon_id": dungeon_id, "reason": "unresolved_position_kind",
                                                   "reference": reference})
                                    continue
                                try:
                                    offset = anchor_offset(reference, projected)
                                except (ValueError, KeyError, decimal.InvalidOperation) as error:
                                    issues.append({"dungeon_id": dungeon_id, "reason": "invalid_anchor_position",
                                                   "spawn_key": spawn.get("key"), "detail": str(error)})
                                else:
                                    resolved.append({"pack_id": definition["pack"]["id"], "authoring": key,
                                                     "encounter_key": encounter["key"], "spawn_key": spawn["key"],
                                                     "offset_m": offset})
            if not definitions and any(obj.get("entities") for _, obj in objects.values()):
                issues.append({"dungeon_id": dungeon_id, "reason": "no_authored_population_policy"})
            if not definitions:
                issues.append({"dungeon_id": dungeon_id, "reason": "no_published_definition_policy"})
            # Lossless originals are retained alongside the projection. No source type,
            # wave trigger, route restriction, objective or player-facing text is replaced.
            destination.write(canonical({"dungeon_id": dungeon_id, "raw": raw,
                                         "runtime_metadata": runtime_dungeons.get(dungeon_id),
                                         "geometry": geometry, "author_definitions": definitions,
                                         "resolved_spawns": resolved, "runtime_type_references": refs}) + "\n")
        for dungeon_id in sorted(set(runtime_dungeons) - found):
            issues.append({"dungeon_id": dungeon_id, "reason": "no_source_layout"})
        for dungeon_id in sorted(set(authored) - found, key=str):
            issues.append({"dungeon_id": dungeon_id, "reason": "no_layout_for_authored_definition"})
    with (output / "runtime-definitions.jsonl").open("w", encoding="utf-8") as destination:
        for dungeon_id, metadata in sorted(runtime_dungeons.items()):
            destination.write(canonical({"dungeon_id": dungeon_id, "metadata": metadata,
                                         "generation_candidate": dungeon_id in candidates,
                                         "existing_site_definition": dungeon_id in existing,
                                         "source_layout_present": dungeon_id in found}) + "\n")
    with (output / "author-policies.jsonl").open("w", encoding="utf-8") as destination:
        for dungeon_id, definitions in sorted(authored.items(), key=lambda pair: str(pair[0])):
            destination.write(canonical({"dungeon_id": dungeon_id, "definitions": definitions}) + "\n")
    for issue in issues:
        issue["scope"] = "required" if issue["dungeon_id"] in baseline else "out_of_scope"
    if args.existing_ids is None:
        issues.append({"reason": "existing_site_ids_not_supplied", "scope": "required"})
    blocking = [issue for issue in issues if issue["scope"] == "required"]
    gaps = collections.defaultdict(list)
    for issue in blocking:
        if "dungeon_id" in issue:
            gaps[issue["dungeon_id"]].append(issue)
    coverage = {"generation_candidate_count": len(candidates), "baseline_count": len(baseline),
                "gap_definition_count": len(gaps),
                "definitions": [{"dungeon_id": dungeon_id,
                                 "generation_candidate": dungeon_id in candidates,
                                 "existing_site_definition": dungeon_id in existing,
                                 "metadata": runtime_dungeons.get(dungeon_id),
                                 "published_packs": [definition["pack"] for definition in authored.get(dungeon_id, [])],
                                 "reasons": sorted({issue["reason"] for issue in entries}),
                                 "issues": entries}
                                for dungeon_id, entries in sorted(gaps.items())]}
    (output / "coverage-gaps.json").write_text(canonical(coverage) + "\n", encoding="utf-8")
    report = {"schema": SCHEMA, "source_build": SOURCE_BUILD, "runtime_build": runtime_build,
              "source_archive_sha256": digest(args.records), "source_members": members,
              "runtime_exports_sha256": {path.name: digest(path) for path in [types_path, dungeon_path, build_path, names_path]},
              "existing_ids_sha256": digest(args.existing_ids) if args.existing_ids else None,
              "generation_candidate_ids": sorted(candidates), "existing_dungeon_ids": sorted(existing),
              "pack_inputs": identities, "selected_packs": [value[0] for value in selected.values()],
              "counts": dict(counts), "issues": issues,
              "issue_counts": dict(collections.Counter(issue["reason"] for issue in issues)),
              "required_issue_counts": dict(collections.Counter(issue["reason"] for issue in blocking)),
              "dungeons_sha256": digest(output / "dungeons.jsonl"),
              "runtime_definitions_sha256": digest(output / "runtime-definitions.jsonl"),
              "author_policies_sha256": digest(output / "author-policies.jsonl"),
              "coverage_gaps_sha256": digest(output / "coverage-gaps.json"),
              "deployable": not blocking}
    (output / "compatibility.json").write_text(canonical(report) + "\n", encoding="utf-8")
    print(canonical({key: report[key] for key in ["source_archive_sha256", "counts", "issue_counts", "deployable"]}))
    return 0 if report["deployable"] else 2


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--records", required=True, type=Path)
    parser.add_argument("--packs", required=True, type=Path)
    parser.add_argument("--runtime-exports", required=True, type=Path)
    parser.add_argument("--existing-ids", type=Path,
                        help="read-only JSON dungeon ID array exported by the deployment owner")
    parser.add_argument("--output", required=True, type=Path)
    return convert(parser.parse_args())


if __name__ == "__main__":
    sys.exit(main())
