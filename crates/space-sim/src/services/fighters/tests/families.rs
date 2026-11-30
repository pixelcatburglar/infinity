//! Public Lua/RPC consumers for carrier mobility, electronic warfare and damage.
//! Each scenario uses published fighter operands and the native actor engines;
//! the committed kamikaze and inventory/custody scenarios are not replayed here.
mod fixture;
mod mobility;
mod ewar;
mod damage;
