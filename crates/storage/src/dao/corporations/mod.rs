//! Corporation persistence for registry, roles, enlistment, shares, dividends, votes and
//! sanctioned vote actions.
//! Services mirror `eve/client/script/ui/services/corporation` and voting UI calls.
//! Sources include corporations, characters, share holdings, receipts and vote tables.
//! Policy, transactions and notifications are not implemented here.

pub mod audit;
pub mod members;
pub mod enlistment;
pub mod dividends;
pub mod shares;
pub mod votes;
pub mod sanctions;
pub mod lookup;
pub mod registry;
pub mod dispatch;
pub mod roles;
pub mod pending_kicks;
pub mod tax;
pub mod wars;
pub mod settings;
pub mod medals;
pub mod recruitment;
pub mod aggression;
