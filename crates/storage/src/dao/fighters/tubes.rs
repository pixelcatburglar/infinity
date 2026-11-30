//! One tube binding per carrier flag. Task generation, start and deadline are unique to that binding.

use crate::Executor;

#[derive(Clone, Debug, PartialEq)]
pub struct Tube {
    pub controller_ship_id: i64,
    pub tube_flag: i32,
    pub squadron_id: Option<i64>,
    pub class: String,
    pub task: Option<String>,
    pub phase: String,
    pub generation: i64,
    pub started_at: Option<i64>,
    pub deadline: Option<i64>,
    pub revision: i64,
}

impl Tube {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { controller_ship_id: row.get("controller_ship_id"), tube_flag: row.get("tube_flag"), squadron_id: row.get("squadron_id"), class: row.get("class"), task: row.get("task"), phase: row.get("phase"), generation: row.get("generation"), started_at: row.get("started_at"), deadline: row.get("deadline"), revision: row.get("revision") }
    }
}

pub async fn list(ex: &(impl Executor + ?Sized), ship: i64) -> Result<Vec<Tube>, crate::Error> {
    Ok(ex.query("SELECT controller_ship_id, tube_flag, squadron_id, class, task, phase, generation, started_at, deadline, revision FROM game.fighter_tubes WHERE controller_ship_id=$1 ORDER BY tube_flag", &[&ship]).await?.iter().map(Tube::from_row).collect())
}

pub async fn insert(ex: &(impl Executor + ?Sized), row: &Tube) -> Result<u64, crate::Error> {
    ex.execute("INSERT INTO game.fighter_tubes (controller_ship_id, tube_flag, squadron_id, class, task, phase, generation, started_at, deadline, revision) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
        &[&row.controller_ship_id, &row.tube_flag, &row.squadron_id, &row.class, &row.task, &row.phase, &row.generation, &row.started_at, &row.deadline, &row.revision]).await
}

pub async fn advance(ex: &(impl Executor + ?Sized), row: &Tube) -> Result<Option<Tube>, crate::Error> {
    Ok(ex.query_opt("UPDATE game.fighter_tubes SET squadron_id=$4, task=$5, phase=$6, generation=$7, started_at=$8, deadline=$9, class=$10, revision=revision+1 WHERE controller_ship_id=$1 AND tube_flag=$2 AND revision=$3 RETURNING controller_ship_id, tube_flag, squadron_id, class, task, phase, generation, started_at, deadline, revision",
        &[&row.controller_ship_id, &row.tube_flag, &row.revision, &row.squadron_id, &row.task, &row.phase, &row.generation, &row.started_at, &row.deadline, &row.class]).await?.map(|row| Tube::from_row(&row)))
}
