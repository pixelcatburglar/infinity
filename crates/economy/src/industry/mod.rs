//! Station industry quotes, authorization and closed job mutations.
//! Mirrors the client industry package using immutable SDE and game industry/item rows.
//! Live fit capture, custody capacity and scheduler execution remain server providers.
pub mod authorization;
pub mod mechanics;
pub mod runtime;
pub mod monitor;
use infinity_service::{call::{db_err, notify_error, user_error, CallError}, values::keyval, outbox::Notifications, corporation};
use infinity_storage::{Executor, dao::{industry::{self as industry_dao, Blueprint, Job}, items::loading::ItemQuery}};
use infinity_service::items::load_items;
use infinity_core::{consts::{BLUEPRINT_COPY_QUANTITY, FILETIME_SECOND, INDUSTRY_JOB_STATUS_INSTALLED, INDUSTRY_JOB_STATUS_READY, IX_LOCATION_ID, IX_STACK_SIZE, LOCATION_JUNKYARD}, messages};
use infinity_sde::industry::{MANUFACTURING, RESEARCH_TIME, RESEARCH_MATERIAL, COPYING, INVENTION};
use infinity_dogma::Key;
use marshal::Value;
use std::{collections::HashMap, sync::Arc};
// industry.const
const STATUS_DELIVERED: i32 = 101;
const STATUS_CANCELLED: i32 = 102;
const MAX_MATERIAL_EFFICIENCY: i32 = 10;
const MAX_TIME_EFFICIENCY: i32 = 20;
const INVENTION_MATERIAL_EFFICIENCY: i32 = 2;
const INVENTION_TIME_EFFICIENCY: i32 = 4;
const RESEARCH_TIMES: [f64; 10] = [
    1.0,
    29.0 / 21.0,
    23.0 / 7.0,
    39.0 / 5.0,
    278.0 / 15.0,
    928.0 / 21.0,
    2200.0 / 21.0,
    5251.0 / 21.0,
    4163.0 / 7.0,
    29660.0 / 21.0,
];
/// industry.DISTANCE_PER_LEVEL
const DISTANCE_PER_LEVEL: [i64; 6] = [0, 5, 10, 15, 20, 25];
const SKILL_SUPPLY_CHAIN_MANAGEMENT: i32 = 24268;
const SKILL_SCIENTIFIC_NETWORKING: i32 = 24270;

const STATION_SERVICE_FACTORY: i32 = 14;
const STATION_SERVICE_LABORATORY: i32 = 15;
const GROUP_DECRYPTORS: i32 = 1304;

// dogma attributes
const ATTR_MANUFACTURE_SLOT_LIMIT: i32 = 196;
const ATTR_MANUFACTURE_TIME_MULTIPLIER: i32 = 219;
const ATTR_MANUFACTURING_TIME_RESEARCH_SPEED: i32 = 385;
const ATTR_COPY_SPEED_PERCENT: i32 = 387;
const ATTR_MINERAL_NEED_RESEARCH_SPEED: i32 = 398;
const ATTR_MAX_LABORATORY_SLOTS: i32 = 467;
const ATTR_INVENTION_RESEARCH_SPEED: i32 = 1959;
const ATTR_MANUFACTURE_TIME_PER_LEVEL: i32 = 1982;
const ATTR_INVENTION_PROBABILITY_MULTIPLIER: i32 = 1112;
const ATTR_INVENTION_ME_MODIFIER: i32 = 1113;
const ATTR_INVENTION_TE_MODIFIER: i32 = 1114;
const ATTR_INVENTION_MAX_RUN_MODIFIER: i32 = 1124;


/// A station's industry facility, if it has a factory or a laboratory.
pub struct Facility {
    id: i64,
    type_id: i64,
    owner: i64,
    system: i64,
    security: f64,
    factory: bool,
    laboratory: bool,
}

impl Facility {
    pub fn from_station(sde: &infinity_sde::Sde, station: &infinity_sde::map::Station) -> Option<Self> {
        let factory = sde.industry.has_service(station.operation_id, STATION_SERVICE_FACTORY);
        let laboratory = sde.industry.has_service(station.operation_id, STATION_SERVICE_LABORATORY);
        Self::from_station_services(station, factory, laboratory)
    }

    pub fn from_station_services(station: &infinity_sde::map::Station, factory: bool, laboratory: bool) -> Option<Self> {
        let type_id = station.type_id.expect("SDE industry station has no type_id");
        let system = station.solar_system_id.expect("SDE industry station has no solar_system_id");
        if !factory && !laboratory { return None; }
        Some(Self { id: station.station_id, type_id, owner: station.owner_id.unwrap_or(0),
            system, security: station.security.unwrap_or(0.0), factory, laboratory })
    }

    pub fn activities(&self) -> Vec<i32> {
        let mut a = vec![];
        if self.factory {
            a.push(MANUFACTURING);
        }
        if self.laboratory {
            a.extend([RESEARCH_TIME, RESEARCH_MATERIAL, COPYING, INVENTION]);
        }
        a
    }

    pub fn tax(&self) -> f64 {
        infinity_config::game().industry.npc_facility_tax
    }

    pub fn system_index(&self) -> f64 {
        infinity_config::game().industry.system_cost_index
    }

    pub fn tax_settings(&self) -> Value {
        keyval([
            ("taxCorporation", Value::Float(self.tax())),
            ("taxAlliance", Value::None),
            ("taxStandingsHorrible", Value::None),
            ("taxStandingsBad", Value::None),
            ("taxStandingsNeutral", Value::None),
            ("taxStandingsGood", Value::None),
            ("taxStandingsHigh", Value::None),
        ])
    }

    /// industryCommon.Facility data.
    pub fn data(&self) -> Value {
        let empty = || Value::list([]);
        let activities = self.activities();
        let s = Value::str;
        Value::Dict(vec![
            (s("facilityID"), Value::Int(self.id)),
            (s("typeID"), Value::Int(self.type_id)),
            (s("ownerID"), Value::Int(self.owner)),
            (s("tax"), Value::Float(self.tax())),
            (s("solarSystemID"), Value::Int(self.system)),
            (s("online"), Value::Bool(true)),
            (s("serviceAccess"), Value::Dict(vec![])),
            (s("sccTaxModifier"), Value::Float(1.0)),
            (s("rigModifiers"), empty()),
            (
                s("globalModifiers"),
                Value::Dict(vec![
                    (s("faction"), Value::Float(1.0)),
                    (s("system"), Value::Dict(activities.iter().map(|a| (Value::Int(*a as i64), Value::Float(self.system_index()))).collect())),
                ]),
            ),
            (
                s("activities"),
                Value::Dict(activities.iter().map(|a| (Value::Int(*a as i64), Value::tuple([empty(), empty(), empty(), empty(), empty(), empty()]))).collect()),
            ),
        ])
    }

}

pub fn facility(sde: &infinity_sde::Sde, id: i64) -> Result<Facility, CallError> {
    sde.map.station(id).and_then(|s| Facility::from_station(sde, s))
        .ok_or_else(|| notify_error(messages::NO_INDUSTRIAL_SERVICES))
}



/// The job data industryCommon.JobData reads.
pub fn job_keyval(job: &Job) -> Value {
    let opt = |v: Option<i64>| v.map(Value::Int).unwrap_or(Value::None);
    keyval([
        ("jobID", Value::Int(job.id)),
        ("installerID", Value::Int(job.installer)),
        ("ownerID", Value::Int(job.owner)),
        ("activityID", Value::Int(job.activity as i64)),
        ("blueprintID", Value::Int(job.blueprint_id)),
        ("blueprintTypeID", Value::Int(job.blueprint_type as i64)),
        ("blueprintCopy", Value::Bool(job.blueprint_copy)),
        ("blueprintLocationID", Value::Int(job.blueprint_location)),
        ("blueprintLocationFlagID", Value::Int(job.blueprint_flag as i64)),
        ("facilityID", Value::Int(job.facility)),
        ("stationID", Value::Int(job.facility)),
        ("solarSystemID", Value::Int(job.system)),
        ("inputLocationID", Value::Int(job.input_location)),
        ("inputFlagID", Value::Int(job.input_flag as i64)),
        ("outputLocationID", Value::Int(job.output_location)),
        ("outputFlagID", Value::Int(job.output_flag as i64)),
        ("runs", Value::Int(job.runs as i64)),
        ("licensedRuns", Value::Int(job.licensed_runs as i64)),
        ("successfulRuns", opt(job.successful_runs.map(|v| v as i64))),
        ("productTypeID", opt(job.product_type.map(|v| v as i64))),
        ("optionalTypeID", opt(job.optional_type.map(|v| v as i64))),
        ("optionalTypeID2", Value::None),
        ("cost", Value::Float(job.cost)),
        ("probability", Value::Float(job.probability)),
        ("timeInSeconds", Value::Int(job.time)),
        ("startDate", Value::Int(job.start)),
        ("endDate", Value::Int(job.end)),
        ("pauseDate", Value::None),
        ("completedDate", opt(job.completed)),
        ("completedCharacterID", opt(job.completed_by)),
        ("status", Value::Int(job.status as i64)),
    ])
}

pub async fn job(db: &(impl Executor + ?Sized), id: i64) -> Result<Job, CallError> {
    industry_dao::job(db, id).await.map_err(db_err)?
        .ok_or_else(|| user_error(messages::MSG_INDUSTRY_JOB_NOT_FOUND, vec![]))
}

pub async fn tell_job(db: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + ?Sized), j: &Job) -> Result<(), CallError> {
    let successful = j.successful_runs.map(|v| Value::Int(v as i64)).unwrap_or(Value::None);
    let args = vec![Value::Int(j.id), Value::Int(j.owner), Value::Int(j.blueprint_id), Value::Int(j.installer), Value::Int(j.status as i64), successful];
    let mut recipients = if corporation::is_player_corp(j.owner) {
        infinity_storage::dao::characters::members::active_ids(db, j.owner).await.map_err(db_err)?
    } else { vec![j.owner] };
    recipients.sort_unstable();
    recipients.dedup();
    for recipient in recipients {
        outbox.notify_pilot(recipient, "OnIndustryJob", args.clone());
        outbox.notify_pilot(recipient, "OnBlueprintsUpdated", vec![Value::Int(j.owner)]);
    }
    Ok(())
}


#[cfg(test)] mod tests;
