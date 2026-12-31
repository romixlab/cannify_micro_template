//! What the firmware (`../firmware/`) and the bootloader (`../bootloader/`) of the B129A share.
//!
//! - [`clock`]: the clock tree, the flash prefetch and the backup registers
//! - [`can`]: FDCAN1 on its pins, the bit timing, the filters and the framing
//! - [`chorus`]: the node id and what the board tells about itself on the bus
//! - [`settings`]: the settings record in flash, which the firmware writes and the bootloader only reads
//!
//! Nothing here logs: both programs report errors in their own way, and the bootloader has no log.
#![no_std]

pub mod can;
pub mod chorus;
pub mod clock;
pub mod settings;
