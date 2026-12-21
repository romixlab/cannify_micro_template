//! WireWeaver bus API of the cannify_micro boards on one CAN bus (Chorus), served by `../firmware/src/chorus.rs`.
//!
//! A bus API names what the nodes of one bus share: the roles, which are traits with an id in the `ww_global` ledger,
//! the groups of nodes and the sync points. A request on the bus names a role by that id, so every node answers it
//! with the handlers of its own API. The crate name and version identify the bus API on the wire, as for the
//! device's API: bump the version with every change and keep groups and sync points append-only.
#![no_std]

use ww_api::prelude::*;
use ww_indication::Indication;

/// The bus of the cannify_micro boards.
#[chorus_bus]
#[effect(actuate)]
pub trait CannifyMicroBus {
    /// Every board's indication (D14), reached by `ww_indication::Indication`'s id.
    ww_impl!(leds: Indication);
    /// Boards whose LEDs follow one command: a write of `mode` to the group sets them all.
    group!(lamps: Indication, members = 8);
}
