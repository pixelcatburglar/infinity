//! Startup projections of typed industry blueprints and station operations.
//! Consumers mirror `eve/client/script/industry`; unsupported activities and native tables are omitted.

use crate::Executor;
use infinity_sde::industry::{MANUFACTURING, RESEARCH_TIME, RESEARCH_MATERIAL, COPYING, INVENTION};
use infinity_sde::rows::industry::{Head, Part, Operation};
use tokio_postgres::Row;

fn head_from_row(r: &Row) -> Head { Head { blueprint: r.get("blueprint"), activity: r.get("activity"), time: r.get("time"), max_production_limit: r.get("max_production_limit") } }
fn part_from_row(r: &Row) -> Part { Part { blueprint: r.get("blueprint"), activity: r.get("activity"), part: r.get("part"), type_id: r.get("type_id"), quantity: r.get("quantity"), level: r.get("level"), probability: r.get("probability") } }
fn operation_from_row(r: &Row) -> Operation { Operation { operation_id: r.get("operation_id"), services: r.get("services") } }

fn names() -> String {
    format!("(VALUES ({MANUFACTURING}, 'manufacturing'), ({RESEARCH_TIME}, 'research_time'), ({RESEARCH_MATERIAL}, 'research_material'), ({COPYING}, 'copying'), ({INVENTION}, 'invention')) AS a(activity, name)")
}
pub async fn activities(ex: &(impl Executor + ?Sized)) -> Result<Vec<Head>, crate::Error> {
    let sql = format!("SELECT b.blueprint_type_id::int AS blueprint, a.activity, (b.activities->a.name->>'time')::float8 AS time, COALESCE(b.max_production_limit, 1)::int AS max_production_limit FROM sde.blueprints b CROSS JOIN {} WHERE b.activities ? a.name ORDER BY b.blueprint_type_id, a.activity", names());
    Ok(ex.query(&sql, &[]).await?.iter().map(head_from_row).collect())
}
pub async fn parts(ex: &(impl Executor + ?Sized)) -> Result<Vec<Part>, crate::Error> {
    let sql = format!("SELECT b.blueprint_type_id::int AS blueprint, a.activity, p.part, (e.value->>'typeID')::int AS type_id, COALESCE((e.value->>'quantity')::bigint, 1) AS quantity, COALESCE((e.value->>'level')::int, 0) AS level, COALESCE((e.value->>'probability')::float8, 1) AS probability FROM sde.blueprints b CROSS JOIN {} CROSS JOIN (VALUES ('materials'), ('products'), ('skills')) p(part) CROSS JOIN LATERAL jsonb_array_elements(COALESCE(b.activities->a.name->p.part, '[]'::jsonb)) WITH ORDINALITY e(value, ord) WHERE b.activities ? a.name ORDER BY b.blueprint_type_id, a.activity, p.part, e.ord", names());
    Ok(ex.query(&sql, &[]).await?.iter().map(part_from_row).collect())
}
pub async fn operations(ex: &(impl Executor + ?Sized)) -> Result<Vec<Operation>, crate::Error> {
    Ok(ex.query("SELECT operation_id::bigint, COALESCE(service_ids::integer[], ARRAY[]::integer[]) AS services FROM sde.sta_operations ORDER BY operation_id", &[]).await?.iter().map(operation_from_row).collect())
}
