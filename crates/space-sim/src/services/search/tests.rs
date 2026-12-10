//! Three real player search flows through the root dispatcher and startup SDE.
//! Mirrors searchUtil/searchOld: contacts and aliases, map/catalogue discovery,
//! and a crowded directory. Uses live game rows and shared TCP Client fixtures;
//! no fake service, matcher oracle, client GUI or runtime static SQL is used.
mod capture;
mod fixture;
use capture::{Capture, Step};
use crate::services::tests::fixture as shared;
use infinity_core::consts::{search::*, WORMHOLE_SYSTEM_START, WORMHOLE_SYSTEM_END};
use marshal::Value;
use serde_json::{json, Value as Json};
use std::collections::{BTreeMap, BTreeSet};

fn grouped(rows: &[(i64, Vec<i64>)]) -> Json { json!(rows) }
fn empty() -> Json { json!([]) }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with imported EN/ZH SDE and external flock"]
async fn contacts_aliases_live() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = fixture::Contacts::create(&db).await;
    let (mut client, _peer) = crate::services::tests::client(db.clone(),f.owner.character).await;
    let groups = [CHARACTER,CORPORATION,ALLIANCE];
    let expected = grouped(&[(CHARACTER,vec![f.character.character]),(CORPORATION,vec![f.corporation]),(ALLIANCE,vec![f.alliance])]);
    let mut flat = vec![f.character.character,f.corporation,f.alliance]; flat.sort_unstable();
    let renamed = format!("\u{661f}\u{9645}\u{65c5}\u{8005} {}",f.token);
    let literal = format!("100%_Beacon {}",f.token);
    let mut steps = vec![
        Step::query("word-prefix",&format!("aur bea {}",f.token),&groups,PARTIAL_TERMS,expected.clone()),
        Step::query("whole-words",&format!("beacon {}",f.token),&groups,EXACT_TERMS,expected.clone()).keywords(EXACT_TERMS,false,false),
        Step::query("contiguous-phrase",&format!("beacon vault {}",f.token),&groups,EXACT_PHRASE,expected.clone()),
        Step::query("phrase-not-contiguous",&format!("aurora vault {}",f.token),&groups,EXACT_PHRASE,empty()),
        Step::query("full-name",&format!("  {}  ",f.name.to_uppercase()),&groups,EXACT_PHRASE_ONLY,expected.clone()),
        Step::query("flat-deduplicated",&f.name,&[CHARACTER,CORPORATION,ALLIANCE,CHARACTER,CORPORATION],EXACT_PHRASE_ONLY,empty()).quick("flat-deduplicated",json!(flat)),
        Step::query("corp-ticker",&f.alias.to_lowercase(),&[CORPORATION],LEGACY_ALT_NAME,grouped(&[(CORPORATION,vec![f.corporation])])).keywords(LEGACY_ALT_NAME,false,true),
        Step::query("alliance-short-name",&f.alias.to_lowercase(),&[ALLIANCE],LEGACY_ALT_NAME,grouped(&[(ALLIANCE,vec![f.alliance])])),
        Step::query("hide-npc-keeps-players",&f.name,&groups,EXACT_PHRASE_ONLY,expected.clone()).keywords(EXACT_PHRASE_ONLY,true,false),
        Step::query("renamed-old-name",&f.name,&groups,EXACT_PHRASE_ONLY,empty()),
        Step::query("renamed-chinese",&renamed,&groups,EXACT_PHRASE_ONLY,expected.clone()),
        Step::query("literal-percent-underscore",&literal,&groups,PARTIAL_TERMS,expected.clone()),
        Step::query("deleted-dynamic-owners",&literal,&groups,PARTIAL_TERMS,empty()),
    ];
    // The legacy positional order is exact, hideNPC, onlyAltName.
    steps[7].args.extend([Value::Bool(false),Value::Bool(true)]);
    let mut capture = Capture::freeze("contacts_aliases_live",&steps);
    for (index,step) in steps.iter().enumerate() {
        if index == 9 { f.rename(&db,&renamed).await; }
        if index == 11 { f.rename(&db,&literal).await; }
        if index == 12 { f.delete(&db).await; }
        capture.call(&mut client,step).await;
    }
    capture.finish();
    f.cleanup(&db).await;
}

type Catalogue = BTreeMap<i64,BTreeMap<String,BTreeSet<i64>>>;
fn add(catalogue: &mut Catalogue, group: i64, id: i64, name: &str) {
    catalogue.entry(group).or_default().entry(name.to_owned()).or_default().insert(id);
}
fn has_chinese(name: &str) -> bool { name.chars().any(|c|('\u{3400}'..='\u{9fff}').contains(&c)) }

/// An independent full-name equality oracle, not the production matcher. Each
/// request selects a literal startup label and retains every ID with that label.
/// Numeric/canonical constellation and system labels are shared across locales.
fn catalogue(sde: &infinity_sde::Sde) -> Catalogue {
    let mut out = Catalogue::new();
    for (id,name) in sde.npc_corporations.names() { add(&mut out,CORPORATION,id,name); }
    for (id,name) in sde.factions.names() { add(&mut out,FACTION,id,name); }
    for (id,name) in sde.types.names() {
        if sde.types.get(i32::try_from(id).unwrap()).unwrap().published == Some(true) { add(&mut out,ITEM_TYPE,id,name); }
    }
    for (id,name) in sde.map.names() {
        if sde.characters.npc_character(id).is_some_and(|row|!row.deleted) { add(&mut out,CHARACTER,id,name); }
        if sde.map.region(id).is_some() { add(&mut out,REGION,id,name); }
        if sde.map.constellation(id).is_some() { add(&mut out,CONSTELLATION,id,name); }
        if sde.map.station(id).is_some() { add(&mut out,STATION,id,name); }
        if sde.map.is_public_system(id) {
            add(&mut out,if (WORMHOLE_SYSTEM_START..=WORMHOLE_SYSTEM_END).contains(&id) { WORMHOLE } else { SOLAR_SYSTEM },id,name);
        }
        if crate::services::missions::agent(id).is_some() { add(&mut out,AGENT,id,name); }
    }
    out
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with imported EN/ZH SDE and external flock"]
async fn map_catalogue() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner = shared::create(&db).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let (mut client, _peer) = crate::services::tests::client_with_sde(db.clone(),owner.character,sde.clone()).await;
    let names = catalogue(&sde);
    let mut steps = Vec::new(); let mut metadata = Vec::new();
    for group in [AGENT,CHARACTER,CORPORATION,FACTION,CONSTELLATION,SOLAR_SYSTEM,REGION,STATION,ITEM_TYPE,WORMHOLE] {
        let labels = &names[&group];
        for language in ["en","zh"] {
            let shared_label = matches!(group,CONSTELLATION|SOLAR_SYSTEM|WORMHOLE);
            let usable_station = |name: &str, ids: &BTreeSet<i64>| {
                group != STATION || ids.iter().all(|id| {
                    let station = sde.map.station(*id).unwrap();
                    let owner = station.owner_id.unwrap();
                    // A corporation component plus an orbit component proves this
                    // is a composed name, rather than only a system or numeric ID.
                    sde.npc_corporations.names().any(|(id,corp)|id == owner && name.contains(corp) && name.len() > corp.len())
                })
            };
            let selected = labels.iter().find(|(name,ids)| {
                !name.is_empty() && ids.len() <= MAX_RESULT_COUNT && usable_station(name,ids)
                    && if language == "en" { name.is_ascii() && name.chars().any(|c|c.is_ascii_alphabetic()) } else { has_chinese(name) }
            }).or_else(|| {
                if language == "zh" && shared_label { labels.iter().find(|(name,ids)|!name.is_empty() && ids.len() <= MAX_RESULT_COUNT) } else { None }
            }).unwrap_or_else(||panic!("missing real {language} search label for group {group}"));
            let (name,ids) = selected;
            let ids: Vec<_> = ids.iter().copied().collect();
            let expected = grouped(&[(group,ids.clone())]);
            let id = format!("catalogue-{group}-{language}");
            metadata.push(json!({"id":id,"group":group,"language":language,"name":name,"ids":ids,
                "source":"startup SDE literal names, all same-name IDs by full-name equality",
                "shared_canonical_label":language == "zh" && !has_chinese(name),"composed_station":group == STATION}));
            steps.push(Step::query(&id,name,&[group],EXACT_PHRASE_ONLY,expected.clone()));
            let hidden = if matches!(group,AGENT|CHARACTER|CORPORATION|FACTION) { empty() } else { expected.clone() };
            steps.push(Step::query(format!("{id}-hide-npc"),name,&[group],EXACT_PHRASE_ONLY,hidden).keywords(EXACT_PHRASE_ONLY,true,false));
            if group == STATION {
                steps.push(Step::query(format!("{id}-mixed-upwell"),name,&[STRUCTURE,STATION,STRUCTURE_WITH_INLINED_DATA],EXACT_PHRASE_ONLY,expected));
            }
            if group == AGENT {
                let characters = names[&CHARACTER].get(name).unwrap();
                let character_ids: Vec<_> = characters.iter().copied().collect();
                let both = grouped(&[(AGENT,ids.clone()),(CHARACTER,character_ids)]);
                let flat: BTreeSet<_> = ids.iter().copied().chain(characters.iter().copied()).collect();
                steps.push(Step::query(format!("{id}-dual-group"),name,&[AGENT,CHARACTER],EXACT_PHRASE_ONLY,both));
                steps.push(Step::query(format!("{id}-quick"),name,&[AGENT,CHARACTER,AGENT],EXACT_PHRASE_ONLY,empty())
                    .quick(format!("{id}-quick"),json!(flat.into_iter().collect::<Vec<_>>())));
            }
        }
    }
    steps.push(Step::query("unsupported-upwell","unmodeled structure",&[STRUCTURE,STRUCTURE_WITH_INLINED_DATA],EXACT_PHRASE_ONLY,empty()));
    steps.push(Step::query("no-results","universal-search-no-such-celestial-fixture",&[SOLAR_SYSTEM,STATION],EXACT_PHRASE_ONLY,empty()).quick("no-results",empty()));
    let mut unknown = Step::query("unknown-group","unknown",&[i64::MAX],EXACT_PHRASE_ONLY,Json::Null);
    unknown.error = json!({"kind":"UserError","message":infinity_core::messages::MSG_CUSTOM_NOTIFY,
        "params":{"notify":infinity_core::messages::search::UNKNOWN_GROUP}});
    steps.push(unknown);
    let mut capture = Capture::freeze_with_metadata("map_catalogue",&steps,json!({"samples":metadata}));
    for step in &steps { capture.call(&mut client,step).await; }
    capture.finish(); shared::cleanup(&db,owner).await.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with imported EN/ZH SDE and external flock"]
async fn matched_global_cap() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner = shared::create(&db).await.unwrap();
    let token = format!("Directory{}",owner.character);
    let nonmatching = fixture::candidates(&db,owner,&format!("Before{token}"),MAX_RESULT_COUNT as i64 + 1).await;
    let mut matching = fixture::candidates(&db,owner,&token,MAX_RESULT_COUNT as i64 + 1).await;
    matching.sort_unstable();
    assert!(nonmatching.iter().max().unwrap() < matching.iter().min().unwrap());
    let sde = crate::tests::shared_sde(&db).await;
    let corp = shared::create_corporation(&db,owner.character,sde.map.stations().next().unwrap().station_id).await.unwrap();
    db.execute("UPDATE game.corporations SET name=$2 WHERE corporation_id=$1", &[&corp,&token]).await.unwrap();
    let (mut client,_peer) = crate::services::tests::client(db.clone(),owner.character).await;
    let page = matching[..MAX_RESULT_COUNT].to_vec();
    let directory_quick: Vec<_> = matching.iter().copied().chain([corp]).collect::<BTreeSet<_>>().into_iter().take(MAX_RESULT_COUNT).collect();
    let names = catalogue(&sde);
    let phrase = names[&AGENT].keys().find(|name|name.is_ascii() && name.split_whitespace().count() >= 2)
        .expect("real English multiword agent name").split_whitespace().collect::<Vec<_>>().join(" ");
    let dual_matching = fixture::candidates(&db,owner,&format!("{phrase} Captured{}",owner.character),MAX_RESULT_COUNT as i64 + 1).await;
    // A literal, space-delimited fixture phrase enumerates all static aliases
    // independently of the production matcher. Dynamic names above are authored.
    let needle = format!(" {phrase} ");
    let mut pairs = BTreeSet::new();
    for group in [AGENT,CHARACTER] {
        for (name,ids) in &names[&group] {
            let literal = format!(" {} ",name.split_whitespace().collect::<Vec<_>>().join(" "));
            if literal.contains(&needle) { pairs.extend(ids.iter().map(|id|(group,*id))); }
        }
    }
    assert!(pairs.iter().any(|(group,id)|*group == AGENT && pairs.contains(&(CHARACTER,*id))));
    assert!(pairs.len() < MAX_RESULT_COUNT, "choose a specific full agent name");
    let npc_pairs = pairs.clone();
    pairs.extend(dual_matching.iter().map(|id|(CHARACTER,*id)));
    let mut dual_grouped: BTreeMap<i64,Vec<i64>> = BTreeMap::new();
    for (group,id) in pairs.iter().copied().take(MAX_RESULT_COUNT) { dual_grouped.entry(group).or_default().push(id); }
    let dual_query = json!(dual_grouped.into_iter().collect::<Vec<_>>());
    let dual_quick: Vec<_> = pairs.iter().map(|(_,id)|*id).collect::<BTreeSet<_>>().into_iter().take(MAX_RESULT_COUNT).collect();
    assert_eq!(dual_quick.len(),MAX_RESULT_COUNT);
    let steps = vec![
        Step::query("post-match-global-page",&token,&[CORPORATION,CHARACTER],PARTIAL_TERMS,grouped(&[(CHARACTER,page.clone())])),
        Step::query("post-match-global-quick",&token,&[CHARACTER,CORPORATION,CHARACTER],PARTIAL_TERMS,empty()).quick("post-match-global-quick",json!(directory_quick)),
        Step::query("dual-group-capped-query",&phrase,&[AGENT,CHARACTER],EXACT_PHRASE,dual_query),
        Step::query("dual-group-dedup-before-cap",&phrase,&[AGENT,CHARACTER],EXACT_PHRASE,empty()).quick("dual-group-dedup-before-cap",json!(dual_quick)),
    ];
    let mut capture = Capture::freeze_with_metadata("matched_global_cap",&steps,json!({"nonmatching_candidates":nonmatching.len(),"matching_characters":matching.len(),"matching_corporation":corp,"cap":MAX_RESULT_COUNT,"dual_group_phrase":phrase,"npc_pairs":npc_pairs,"dual_group_players":dual_matching}));
    for step in &steps { capture.call(&mut client,step).await; }
    capture.finish();
    shared::cleanup_corporation(&db,corp,&[],0).await.unwrap();
    let all: Vec<_> = nonmatching.into_iter().chain(matching).chain(dual_matching).collect();
    db.execute("DELETE FROM game.characters WHERE user_id=$1 AND character_id=ANY($2)", &[&owner.account,&all]).await.unwrap();
    shared::cleanup(&db,owner).await.unwrap();
}
