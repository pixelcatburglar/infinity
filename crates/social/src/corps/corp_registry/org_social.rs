//! Registry organization-social argument decoding. Both registry owners use the same
//! bulletin/contact protocol; transactions and business rules live in orgs, with no RPC there.
use infinity_service::call::{Call, CallError, notify_error};
use infinity_core::messages;
use crate::orgs::Request;
use marshal::Value;

pub fn decode(call: &Call<'_>) -> Option<Result<Request, CallError>> {
    let result = || -> Result<Request, CallError> {
        let invalid = || notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION);
        let int = |i| call.args.get(i).and_then(Value::as_int).ok_or_else(invalid);
        let text = |i| call.args.get(i).and_then(Value::as_text).map(|v| v.into_owned()).ok_or_else(invalid);
        let color = |i| match call.args.get(i) { None | Some(Value::None) => Ok(None), Some(v) => v.as_int().and_then(|v| i32::try_from(v).ok()).map(Some).ok_or_else(invalid) };
        let ids = || -> Result<Vec<i64>, CallError> { call.args.first().and_then(Value::items).ok_or_else(invalid)?.iter().map(|v| v.as_int().filter(|v| *v > 0).ok_or_else(invalid)).collect() };
        Ok(match call.method {
            "GetBulletins" => Request::Bulletins,
            "GetCorporateContacts" | "GetAllianceContacts" => Request::Contacts,
            "GetLabels" => Request::Labels,
            "AddBulletin" => {
                let id = call.kwargs.get("bulletinID").or_else(|| call.args.get(2));
                let edit = match id { None | Some(Value::None) => None, Some(v) => Some((v.as_int().filter(|v| *v > 0).ok_or_else(invalid)?, call.kwargs.get("editDateTime").or_else(|| call.args.get(3)).and_then(Value::as_int).ok_or_else(invalid)?)) };
                Request::SaveBulletin { title: text(0)?, body: text(1)?, edit }
            },
            "DeleteBulletin" => Request::DeleteBulletin(int(0)?),
            "UpdateBulletinOrder" => Request::OrderBulletins(ids()?),
            "AddCorporateContact" | "EditCorporateContact" | "AddAllianceContact" | "EditAllianceContact" | "EditContactsRelationshipID" => {
                let relationship = call.kwargs.get("relationshipID").or_else(|| call.args.get(1)).and_then(|v| v.as_float().or_else(|| v.as_int().map(|v| v as f64))).ok_or_else(invalid)?;
                if call.method == "EditContactsRelationshipID" { Request::EditContacts(ids()?, relationship) } else { Request::SetContacts(vec![int(0)?], relationship) }
            },
            "RemoveCorporateContacts" | "RemoveAllianceContacts" => Request::DeleteContacts(ids()?),
            "CreateLabel" => Request::CreateLabel(text(0)?.trim().to_owned(), color(1)?),
            "EditLabel" => Request::EditLabel(int(0)?, match call.args.get(1) { None | Some(Value::None) => None, _ => Some(text(1)?.trim().to_owned()) }, color(2)?),
            "DeleteLabel" => Request::DeleteLabel(int(0)?),
            "AssignLabels" | "RemoveLabels" => Request::ChangeLabels(ids()?, int(1)?, call.method == "AssignLabels"),
            _ => return Err(invalid()),
        })
    };
    if !matches!(call.method, "GetBulletins" | "GetCorporateContacts" | "GetAllianceContacts" | "GetLabels" | "AddBulletin" | "DeleteBulletin" | "UpdateBulletinOrder" | "AddCorporateContact" | "EditCorporateContact" | "AddAllianceContact" | "EditAllianceContact" | "EditContactsRelationshipID" | "RemoveCorporateContacts" | "RemoveAllianceContacts" | "CreateLabel" | "EditLabel" | "DeleteLabel" | "AssignLabels" | "RemoveLabels") { return None; }
    Some(result())
}
