//! What the programs of the B129A share: the firmware (`../firmware/`) and its bootloaders.
//!
//! - [`clock`]: the clock tree, the flash prefetch and the backup registers
//! - [`can`]: FDCAN1 on its pins, the bit timing, the filters and the framing
//! - [`chorus`]: the node id and what the board tells about itself on the bus
//! - [`flash`]: the flash driver, which waits for both banks
//! - [`watchdog`]: the independent watchdog, which a bootloader starts and every program feeds
//! - [`start`]: the boot word, and a bootloader's way into the application
//! - [`settings`]: the settings record in flash, which the firmware writes and the CAN bootloader only reads
//!
//! Nothing here logs: every program reports errors in its own way, and a bootloader has no log.
#![no_std]

pub mod can;
pub mod chorus;
pub mod clock;
pub mod flash;
pub mod settings;
pub mod start;
pub mod watchdog;
