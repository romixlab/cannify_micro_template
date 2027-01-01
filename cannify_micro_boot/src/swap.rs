//! What the swap bootloader and the application of its two slots agree on (feature `swap`): the layout, and what a
//! start does.
//!
//! The layout is chunky's preset `stm32g0b1ce`. The swap, the trial and the way
//! back are embassy-boot's through `chunky_swap`. The rules here are the ones it leaves to the board: when to give up
//! and go to the STM32 ROM bootloader.

use chunky::FlashGeometry;
use chunky::chips::{STM32G0B1CE, STM32G0B1CE_LAYOUT};
use chunky::descriptor::DESCRIPTOR_LEN;

use crate::{BOOT_LOOP_LIMIT, BootWord};

/// Where the flash is mapped.
pub const FLASH_START: u32 = 0x0800_0000;
/// The two slots, the swap state and the version floor.
pub const GEOMETRY: FlashGeometry = STM32G0B1CE;
/// Where the application starts: its vector table.
pub const APP_START: u32 = FLASH_START + GEOMETRY.active.offset;
/// Where all code has to end: the end of flash bank 1 (ES0548 2.2.10), and of the slot.
pub const APP_CODE_END: u32 = FLASH_START + STM32G0B1CE_LAYOUT.code_end;
/// Bytes of a slot that the program may fill: the rest is its descriptor.
pub const APP_LEN: u32 = GEOMETRY.active.len - DESCRIPTOR_LEN as u32;
/// Where the settings start, as an offset from the start of the flash. They stay where the other layouts have them.
pub const SETTINGS_OFFSET: u32 = 0x7_E000;

const _: () = {
    assert!(
        GEOMETRY.active.offset + GEOMETRY.active.len == STM32G0B1CE_LAYOUT.code_end,
        "the slot that runs ends with the bank its code has to stay in"
    );
    assert!(
        GEOMETRY.dfu.offset + GEOMETRY.dfu.len <= SETTINGS_OFFSET,
        "no slot reaches the settings"
    );
    assert!(
        STM32G0B1CE_LAYOUT.code_end == 256 * 1024,
        "flash bank 1 is 256 KB"
    );
};

/// What `chunky_swap::boot` left in the slot that runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// A verified image that runs for the first time: the next reset brings the one before it back, unless the image
    /// confirms itself.
    Trial,
    /// The verified image from before an update that did not confirm, brought back by this start.
    BroughtBack,
    /// A verified image that was confirmed in an earlier run.
    Settled,
    /// No image that can start, and none to go back to.
    Missing,
}

/// What a start does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Start the application.
    Start,
    /// Go to the STM32 ROM bootloader, which installs firmware over USB.
    Rom,
}

/// What a start does by the boot word it found and the slot, and the boot word to write before.
///
/// Every start of the application is counted, and the application clears the count once it is healthy. Another image
/// than the last time starts with a count of its own. A confirmed image that never became healthy in
/// [`BOOT_LOOP_LIMIT`] starts cannot go back: the other slot may hold half a download by then.
///
/// A request for the ROM bootloader is not looked at here: it is carried out before the slots are.
pub const fn decide(word: BootWord, slot: Slot) -> (BootWord, Decision) {
    let starts = match slot {
        Slot::Missing => return (BootWord::rescue(), Decision::Rom),
        Slot::Trial | Slot::BroughtBack => 0,
        Slot::Settled => word.unhealthy_boots,
    };
    if starts >= BOOT_LOOP_LIMIT {
        return (BootWord::rescue(), Decision::Rom);
    }
    let word = BootWord {
        rom_request: false,
        unhealthy_boots: starts + 1,
        ..word
    };
    (word, Decision::Start)
}
