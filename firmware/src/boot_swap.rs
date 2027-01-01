//! `mod boot` behind the swap bootloader (cargo feature `swap`): the same three calls as boot.rs.
//!
//! `bedrock_rom_boot::early` and `after_init` are not used here: the bootloader counts the starts and carries out the
//! request for the STM32 ROM bootloader in the boot word. What is left is the watchdog, which the bootloader started
//! and which cannot be stopped: src/health.rs feeds it and says when this start is healthy. src/update.rs confirms an
//! image on trial then.
//!
//! A flash through the ROM bootloader at 0x08000000 replaces the swap bootloader.

use defmt::{info, unwrap};
use embassy_executor::Spawner;

/// Nothing to tell: the bootloader decided this start.
pub struct Early;

/// First thing in main, before embassy's init: feeds the watchdog.
pub fn early() -> Early {
    crate::health::feed_watchdog();
    Early
}

/// Once RTT is up.
pub fn log(_early: &Early) {
    info!("boot: behind the swap bootloader");
}

/// After embassy's init: the reboot task.
pub fn after_init(spawner: Spawner, _early: &Early) {
    spawner.spawn(unwrap!(crate::reboot::reboot_task()));
}
