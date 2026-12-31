//! The places in flash: chunky's preset `stm32g0b1ce-in-place`, checked against this program's memory.x.

use chunky::FlashGeometry;
use chunky::chips::{STM32G0B1CE_IN_PLACE, STM32G0B1CE_IN_PLACE_LAYOUT};

/// Where the flash is mapped.
pub(crate) const FLASH_START: u32 = 0x0800_0000;
/// Bytes of flash.
pub(crate) const FLASH_LEN: u32 = 512 * 1024;
/// An erase page.
pub(crate) const PAGE_LEN: u32 = 2048;

/// The slot and the progress record.
pub(crate) const GEOMETRY: FlashGeometry = STM32G0B1CE_IN_PLACE;
/// Where the application starts: its vector table.
pub(crate) const APP_START: u32 = FLASH_START + GEOMETRY.active.offset;
/// Where the application's code ends: the end of flash bank 1 (ES0548 2.2.10).
pub(crate) const APP_CODE_END: u32 = FLASH_START + STM32G0B1CE_IN_PLACE_LAYOUT.code_end;

/// The offsets this program may erase and write: the slot and the progress record behind it. Its own pages are before
/// it and the settings after it.
pub(crate) const WRITABLE_START: u32 = GEOMETRY.active.offset;
/// The end of the writable offsets, exclusive.
pub(crate) const WRITABLE_END: u32 = GEOMETRY.state.offset + GEOMETRY.state.len;

const _: () = {
    assert!(
        WRITABLE_START == 64 * 1024,
        "the slot starts behind the 64 KB of the bootloader, see memory.x"
    );
    assert!(
        GEOMETRY.active.offset + GEOMETRY.active.len == GEOMETRY.state.offset,
        "STATE follows the slot"
    );
    assert!(
        WRITABLE_END == 0x7_E000,
        "STATE ends where SETTINGS in memory.x starts"
    );
    assert!(GEOMETRY.erase == PAGE_LEN, "the chip erases pages of 2 KB");
    assert!(APP_CODE_END == 0x0804_0000, "code stays in flash bank 1");
};
