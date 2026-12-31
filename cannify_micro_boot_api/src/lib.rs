//! WireWeaver API of the B129A's bootloader (`../bootloader/`), served over CAN: the update traits of `ww_dfu`.
//!
//! The crate name and version identify the API on the wire, as for the device's API: bump the version with every
//! change and keep the traits in their order.
#![no_std]

use ww_api::prelude::*;

/// A board that waits for firmware.
#[ww_api_root]
pub trait CannifyMicroBoot {
    /// The product, the image in the slot and how updates run.
    ww_impl!(node: ww_dfu::UpdateNode);
    /// Leaves the bootloader for the application.
    ww_impl!(boot: ww_dfu::BootControl);
    /// The chunks in the slot, which a host compares with the new image.
    ww_impl!(inventory: ww_dfu::Inventory);
    /// The update, one step for each call.
    ww_impl!(stage: ww_dfu::Stage);
    /// The update as one stream.
    ww_impl!(bulk: ww_dfu::StageBulk);
}
