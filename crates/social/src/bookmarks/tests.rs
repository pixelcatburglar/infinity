use super::*;
#[test]
fn stored_creator_and_unicode_wire_rows_roundtrip() {
    let folder = dao::Folder { folder_id: 10, owner_id: 20, name: "\u{76ee}\u{5f55}".into(), description: "\u{63cf}\u{8ff0}".into(), is_personal: false, admin_group_id: Some(30), manage_group_id: Some(31), use_group_id: Some(32), view_group_id: Some(33) };
    let sub = dao::Subfolder { subfolder_id: 40, folder_id: 10, creator_id: 21, name: "\u{5b50}\u{76ee}\u{5f55}".into() };
    let bookmark = dao::Bookmark { bookmark_id: 50, folder_id: 10, subfolder_id: Some(40), item_id: Some(60), type_id: Some(70), location_id: 80, x: 1.5, y: 2.5, z: 3.5, memo: "\u{4f4d}\u{7f6e}".into(), note: "\u{7b14}\u{8bb0}".into(), created: 90, expiry: Some(100), creator_id: 22 };
    let f = folder_row(&folder, false, access::VIEW);
    assert_eq!(infinity_service::values::value_field(&f, "creatorID"), Some(&Value::Int(20)));
    assert_eq!(infinity_service::values::value_field(&f, "ownerID"), Some(&Value::Int(20)));
    assert_eq!(infinity_service::values::value_field(&f, "isPersonal"), Some(&Value::Bool(false)));
    assert_eq!(infinity_service::values::value_field(&f, "isActive"), Some(&Value::Bool(false)));
    for (key, id) in [("adminGroupID", 30), ("manageGroupID", 31), ("useGroupID", 32), ("viewGroupID", 33)] { assert_eq!(infinity_service::values::value_field(&f, key), Some(&Value::Int(id))); }
    assert_eq!(infinity_service::values::value_field(&f, "folderName"), Some(&Value::unicode("\u{76ee}\u{5f55}")));
    assert_eq!(infinity_service::values::value_field(&f, "folderID"), Some(&Value::Int(10)));
    assert_eq!(infinity_service::values::value_field(&f, "description"), Some(&Value::unicode("\u{63cf}\u{8ff0}")));
    assert_eq!(infinity_service::values::value_field(&f, "accessLevel"), Some(&Value::Int(access::VIEW)));
    let personal = folder_row(&dao::Folder { is_personal: true, ..folder.clone() }, true, access::PERSONAL);
    assert_eq!(infinity_service::values::value_field(&personal, "accessLevel"), Some(&Value::Int(1)));
    let s = subfolder_row(&sub);
    assert_eq!(infinity_service::values::value_field(&s, "creatorID"), Some(&Value::Int(21)));
    assert_eq!(infinity_service::values::value_field(&s, "subfolderName"), Some(&Value::unicode("\u{5b50}\u{76ee}\u{5f55}")));
    assert_eq!(infinity_service::values::value_field(&s, "subfolderID"), Some(&Value::Int(40)));
    assert_eq!(infinity_service::values::value_field(&s, "folderID"), Some(&Value::Int(10)));
    let b = bookmark_row(&bookmark);
    assert_eq!(infinity_service::values::value_field(&b, "creatorID"), Some(&Value::Int(22)));
    assert_eq!(infinity_service::values::value_field(&b, "subfolderID"), Some(&Value::Int(40)));
    assert_eq!(infinity_service::values::value_field(&b, "memo"), Some(&Value::unicode("\u{4f4d}\u{7f6e}")));
    assert_eq!(infinity_service::values::value_field(&b, "note"), Some(&Value::unicode("\u{7b14}\u{8bb0}")));
    assert_eq!(infinity_service::values::value_field(&b, "x"), Some(&Value::Float(1.5)));
    for (key, value) in [
        ("bookmarkID", Value::Int(50)), ("folderID", Value::Int(10)),
        ("itemID", Value::Int(60)), ("typeID", Value::Int(70)),
        ("flag", Value::None), ("locationID", Value::Int(80)),
        ("y", Value::Float(2.5)), ("z", Value::Float(3.5)),
        ("created", Value::Int(90)), ("expiry", Value::Int(100)),
    ] { assert_eq!(infinity_service::values::value_field(&b, key), Some(&value)); }
    for row in [f, s, b] { assert_eq!(marshal::loads(&marshal::dumps(&row)).unwrap(), row); }
}
