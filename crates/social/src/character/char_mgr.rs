//! Character public and private information, combat history, assets, notes and contacts for `charMgr`.
//! Mirrors `addressbookService.py`, `ccSvc.py`, `bioPanel.py`, `notepad.py` and `infosvc.py`.
//! Uses character descriptions, owner notes, organizations, killmails, items and contacts.
//! Live service-life damage reads remain with the host; personal labels use shared definitions.
use super::*;
use infinity_core::messages::character_profile as messages;
use infinity_service::call::notify_error;
use infinity_storage::dao::characters::biography;

/// bioPanel.py MAXBIOLENGTH; EditPlainTextCore defaults countWithTags=True,
/// so serialized formatting tags count too, in Python 2 Unicode (UTF-16) units.
const MAX_BIO_LENGTH: usize = 2500;

async fn description<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, args: &[Value]) -> CallResult {
    if args.len() != 1 { return Err(notify_error(messages::INVALID_PROFILE_INPUT)); }
    let id = args[0].as_int().filter(|id| *id > 0)
        .ok_or_else(|| notify_error(messages::INVALID_PROFILE_INPUT))?;
    Ok(biography::get(c.db, id).await.map_err(db_err)?.map(Value::unicode).unwrap_or(Value::None))
}

async fn set_description<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, args: &[Value]) -> CallResult {
    if args.len() != 1 { return Err(notify_error(messages::INVALID_PROFILE_INPUT)); }
    let description = args[0].as_text().ok_or_else(|| notify_error(messages::INVALID_PROFILE_INPUT))?;
    if description.encode_utf16().count() > MAX_BIO_LENGTH { return Err(notify_error(messages::BIO_TOO_LONG)); }
    let owner = char_id(c);
    let user = c.user_id;
    if owner <= 0 || user <= 0 || !biography::set(c.db, owner, user, &description).await.map_err(db_err)? {
        return Err(notify_error(messages::CHARACTER_NOT_OWNED));
    }
    Ok(Value::None)
}

async fn public_info<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, id: i64) -> Result<Value, CallError> {
    let r = infinity_storage::dao::characters::social::public_info(c.db, id, FILETIME_SECOND, FILETIME_UNIX_EPOCH).await.map_err(db_err)?;
    let Some(r) = r else { return Ok(Value::None) };
    let opt = |v: Option<i32>| v.map(|v| Value::Int(v as i64)).unwrap_or(Value::None);
    Ok(keyval([
        ("characterID", Value::Int(id)),
        ("characterName", Value::unicode(r.name)),
        ("typeID", Value::Int(TYPE_CHARACTER as i64)),
        ("corporationID", Value::Int(r.corporation_id)),
        ("allianceID", Value::None),
        ("raceID", Value::Int(r.race_id as i64)),
        ("bloodlineID", Value::Int(r.bloodline_id as i64)),
        ("ancestryID", opt(r.ancestry_id)),
        ("schoolID", opt(r.school_id)),
        ("gender", Value::Int(r.gender_id as i64)),
        ("createDateTime", Value::Int(r.created)),
        ("startDateTime", Value::Int(r.created)),
        ("description", Value::unicode(r.description)),
        ("title", Value::unicode("")),
        ("militiaFactionID", Value::None),
    ]))
}

/// `invInventory(containerGlobal).GetAssetWorth()` -> (assetWorth, plexWorth), valued
/// at the cheapest ask of each type.
async fn asset_worth<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>) -> CallResult {
    let worth = infinity_storage::dao::items::social::worth(c.db, char_id(c)).await.map_err(db_err)?;
    Ok(Value::tuple([Value::Float(worth), Value::Float(0.0)]))
}

/// charactersheet.GetHomeStationRow(): KeyVal(stationID, solarSystemID, stationTypeID);
/// the map reads `.stationID` before checking it, so no home station is a None stationID.
async fn home_station_row<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, me: i64) -> CallResult {
    let id = infinity_storage::dao::characters::social::home_station_id(c.db, me).await.map_err(db_err)?;
    let Some(r) = id.and_then(|id| c.sde.map.station(id)) else {
        return Ok(keyval([
            ("stationID", Value::None),
            ("solarSystemID", Value::None),
            ("stationTypeID", Value::None),
        ]));
    };
    let solar_system_id = r.solar_system_id.ok_or_else(|| CallError::Internal(anyhow::anyhow!("home station solar_system_id is null")))?;
    let type_id = r.type_id.ok_or_else(|| CallError::Internal(anyhow::anyhow!("home station type_id is null")))?;
    Ok(keyval([
        ("stationID", Value::Int(r.station_id)),
        ("solarSystemID", Value::Int(solar_system_id)),
        ("stationTypeID", Value::Int(type_id)),
    ]))
}

pub(super) async fn dispatch<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, call: &Call<'_>) -> Option<CallResult> {
    let me = char_id(c);
    Some(match (call.service, call.method) {
        ("charMgr", "GetCharacterDescription") => description(c, call.args).await,
        ("charMgr", "SetCharacterDescription") => set_description(c, call.args).await,
        ("charMgr", "GetOwnerNoteLabels") => owner_notes::labels(c, call.args).await,
        ("charMgr", "AddOwnerNote") => owner_notes::add(c, call.args).await,
        ("charMgr", "EditOwnerNote") => owner_notes::edit(c, call.args).await,
        ("charMgr", "GetOwnerNote") => owner_notes::get(c, call.args).await,
        ("charMgr", "RemoveOwnerNote") => owner_notes::remove(c, call.args).await,
        ("charMgr", "GetCharacterCreationDate") => profile::creation_date(c, call.args).await,
        ("charMgr", "GetPrivateInfo") => profile::private_info(c, call.args).await,
        ("charMgr", "GetOrganizationInfoForCharacters") => profile::organizations(c, call.args).await,
        ("charMgr", "GetRecentShipKillsAndLosses") => profile::recent_kills_and_losses(c, call.args).await,
        ("charMgr", "GetContactList") => contact_labels::list(c, call.args).await,
        ("charMgr", "GetLabels" | "CreateLabel" | "EditLabel" | "DeleteLabel" | "AssignLabels" | "RemoveLabels") => contact_labels::execute(c, call).await,
        ("charMgr", "AddContact") => contacts::add_edit(c, call.args, false).await,
        ("charMgr", "EditContact") => contacts::add_edit(c, call.args, true).await,
        ("charMgr", "EditContactsRelationshipID") => contacts::batch(c, call.args, contacts::Batch::Relationship).await,
        ("charMgr", "DeleteContacts") => contacts::batch(c, call.args, contacts::Batch::Delete).await,
        ("charMgr", "BlockOwners") => contacts::batch(c, call.args, contacts::Batch::Block(true)).await,
        ("charMgr", "UnblockOwners") => contacts::batch(c, call.args, contacts::Batch::Block(false)).await,
        ("charMgr", "GetPublicInfo") => {
            let id = call.args.first().and_then(|v| v.as_int()).unwrap_or(me);
            public_info(c, id).await
        }
        // A one-row list (characterInfoWindow reads [0].description, .militiaFactionID).
        ("charMgr", "GetPublicInfo3") => {
            let id = call.args.first().and_then(|v| v.as_int()).unwrap_or(me);
            public_info(c, id).await.map(|info| if info.is_none() { info } else { Value::list([info]) })
        }
        ("charMgr", "GetAssetWorth") => asset_worth(c).await,

        ("charMgr", "GetHomeStationRow") => home_station_row(c, me).await,
        // Assets window (invCache global inventory): stations holding the character's items...
        ("charMgr", "ListStations") => match infinity_storage::dao::items::social::stations(c.db, me).await {
            Ok(rows) => rows.iter().filter_map(|r| c.sde.map.station(r.location_id).map(|station| {
                let type_id = station.type_id.ok_or_else(|| CallError::Internal(anyhow::anyhow!("station {} has no type", r.location_id)))?;
                let system_id = station.solar_system_id.ok_or_else(|| CallError::Internal(anyhow::anyhow!("station {} has no solar system", r.location_id)))?;
                Ok(vec![Value::Int(r.location_id), Value::Int(r.count), Value::Int(type_id), Value::Int(system_id)])
            })).collect::<Result<Vec<_>, CallError>>().map(|rows| rowset(
                &["stationID", "itemCount", "typeID", "solarSystemID"], rows,
            )),
            Err(e) => Err(db_err(e)),
        },
        // ...the items at one of them...
        ("charMgr", "ListStationItems") => {
            let station = call.args.first().and_then(|v| v.as_int()).unwrap_or(0);
            infinity_service::items::load_items(c.db, c.sde, infinity_storage::dao::items::loading::ItemQuery::LocationOwner(station, me)).await.map_err(db_err).map(|items| Value::list(items.iter().map(|i| infinity_service::items::item_row(&i))))
        }
        // ...and everything the character owns, inside containers and ships too (asset search).
        ("charMgr", "ListIncludingContainers") => {
            infinity_service::items::load_items(c.db, c.sde, infinity_storage::dao::items::loading::ItemQuery::OwnerExceptSelf(me)).await.map_err(db_err).map(|items| Value::list(items.iter().map(|i| infinity_service::items::item_row(&i))))
        }
        // The info window's private notes are scoped to this character.
        ("charMgr", "GetNote") => {
            let item = call.args.first().and_then(|v| v.as_int()).unwrap_or(0);
            match infinity_storage::dao::characters::social::note(c.db, me, item).await {
                Ok(r) => Ok(r.map(Value::unicode).unwrap_or(Value::None)),
                Err(e) => Err(db_err(e)),
            }
        }
        ("charMgr", "SetNote") => {
            let item = call.args.first().and_then(|v| v.as_int()).unwrap_or(0);
            let note = call.args.get(1).and_then(|v| v.as_text()).map(|t| t.into_owned()).unwrap_or_default();
            let r = if note.trim().is_empty() {
                infinity_storage::dao::characters::social::delete_note(c.db, me, item).await
            } else {
                infinity_storage::dao::characters::social::set_note(c.db, me, item, &note).await
            };
            r.map(|_| Value::None).map_err(db_err)
        }
        _ => return None,
    })
}
