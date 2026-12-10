//! Exact cold project increments from one fully accepted source action.
//! Hull/fitting/implant prices are frozen loss inputs, never claim-time prices.
//! Shared rational arithmetic preserves decimal insurance and binary scalar
//! precision; no wallet rounding is performed by progress accounting.
use infinity_core::binary_amount::{BinaryAmount, rational::{self, RationalAmount}};
use crate::lua::{events::combat::ValuationCategory, content::corporation_projects::model::{Method, Multiplier}};
use super::{source::Amount, super::Error};

pub(super) fn action(amount: &Amount, method: Method, multiplier: &Option<Multiplier>, include_implants: bool) -> Result<RationalAmount, Error> {
    match amount {
        Amount::Units(units) => Ok(RationalAmount::from_units(*units)),
        Amount::Layers(layers) => {
            let selected: &[BinaryAmount] = match method {
                Method::DamageShip => layers,
                Method::RemoteRepairShield => &layers[..1],
                Method::RemoteRepairArmor => &layers[1..2],
                _ => return Err(Error::Invalid),
            };
            let mut total = RationalAmount::default();
            for layer in selected { total = total.checked_add(&RationalAmount::from_binary(layer)?)?; }
            Ok(total)
        }
        Amount::InsuredLoss(loss) => {
            // Missing prices and old unknown destruction quantities remain
            // explicitly recorded in the immutable source, never repriced.
            let components = loss.components.iter().filter_map(|component| {
                if component.category == ValuationCategory::Cargo
                    || (component.category == ValuationCategory::DestroyedImplant && !include_implants) { return None; }
                let price = component.unit_price.as_ref()?;
                let destroyed = component.destroyed_quantity?;
                (destroyed > 0).then_some((price, destroyed))
            });
            let one = BinaryAmount { coefficient: "1".into(), exponent: 0 };
            let scalar = match multiplier { Some(Multiplier::Scalar(value)) => &value.exact, _ => &one };
            rational::loss_progress(components, loss.npc_insurance_paid, scalar).map_err(Error::from)
        }
    }
}
