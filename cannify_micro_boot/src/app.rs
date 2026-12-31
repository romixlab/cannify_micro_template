//! What the application behind the bootloader needs (feature `app`): where its slot is, what the slot's descriptor
//! says about it, when it is healthy and where its reboots go.
//!
//! Plain constants and functions, so they are tested on a PC. The layout is chunky's preset `stm32g0b1ce-in-place`.

use chunky::chips::STM32G0B1CE_IN_PLACE;
pub use chunky::descriptor::{DESCRIPTOR_LEN, ImageDescriptor};

use crate::PRODUCT_ID;

/// Where the flash is mapped.
pub const FLASH_START: u32 = 0x0800_0000;
/// Where the application starts: its vector table.
pub const APP_START: u32 = FLASH_START + STM32G0B1CE_IN_PLACE.active.offset;
/// Bytes of the slot, the descriptor included.
pub const SLOT_LEN: u32 = STM32G0B1CE_IN_PLACE.active.len;
/// Where all code has to end: the end of flash bank 1 (ES0548 2.2.10).
pub const APP_CODE_END: u32 = 0x0804_0000;
/// The flash layout, as `ww_dfu::UpdateNode::node` tells it to a host.
pub const GEOMETRY_ID: u32 = STM32G0B1CE_IN_PLACE.id();
/// Where the slot's descriptor starts: the last bytes of the slot.
pub const DESCRIPTOR_ADDR: u32 = APP_START + SLOT_LEN - DESCRIPTOR_LEN as u32;

/// What the descriptor says about the image in the slot, `None` when it is not one for this board.
///
/// The seal is not checked: the bootloader verified the whole slot before it started the application.
pub fn running_image(raw: &[u8; DESCRIPTOR_LEN]) -> Option<ImageDescriptor> {
    let (body, _seal) = raw.split_first_chunk::<{ ImageDescriptor::ENCODED_LEN }>()?;
    let descriptor = ImageDescriptor::from_fixed(body).ok()?;
    descriptor.check().ok()?;
    let is_ours = descriptor.product_id == PRODUCT_ID && descriptor.geometry_id == GEOMETRY_ID;
    is_ours.then_some(descriptor)
}

/// The words in RAM that ask the application to go to the STM32 ROM bootloader at its next start.
pub const ROM_ORDER: [u32; 2] = [0x0B12_907D, !0x0B12_907D];
/// Where [`ROM_ORDER`] is written: the last 16 bytes of RAM, which neither program's memory.x gives to anything.
/// The bootloader uses the lower 64 KB only, so the words stay over its run.
pub const ROM_ORDER_ADDR: u32 = 0x2000_0000 + 144 * 1024 - 16;

/// The link a request came over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// The USB-C connector.
    Usb,
    /// The CAN bus.
    Can,
}

/// What `ww_dfu::BootControl::reboot` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    /// The application again.
    App,
    /// The program that installs firmware.
    Updater,
}

/// Where a reboot goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// Through the bootloader into the application.
    App,
    /// The bootloader stays, and serves updates over CAN.
    CanBootloader,
    /// The STM32 ROM bootloader, with USB DFU.
    RomUsb,
}

/// Where a reboot asked over `link` goes: the updater is the one that the link reaches.
///
/// The CAN bootloader has no USB, so a host on USB gets the ROM bootloader.
pub const fn reboot_target(link: Link, asked: Asked) -> Target {
    match (asked, link) {
        (Asked::App, _) => Target::App,
        (Asked::Updater, Link::Can) => Target::CanBootloader,
        (Asked::Updater, Link::Usb) => Target::RomUsb,
    }
}

/// How long an application runs before it counts as healthy without a link: a board on a bench may have neither a
/// host nor another node.
pub const STEADY_AFTER_SECS: u64 = 60;

/// What the application has seen since its start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Answers {
    /// A USB host gave the board an address or opened a session.
    pub usb: bool,
    /// Another node of the CAN bus acknowledged a frame of this board.
    pub can: bool,
    /// It ran for [`STEADY_AFTER_SECS`] without a reset.
    pub steady: bool,
}

impl Answers {
    /// Whether the application is healthy: one of its links works, so a host can reach it to update it, or it ran
    /// long enough not to be a boot loop.
    pub const fn proves_healthy(self) -> bool {
        self.usb || self.can || self.steady
    }
}
