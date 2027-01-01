//! What the swap bootloader and the application of its two slots agree on (feature `swap`): the layout, and what a
//! start does.
//!
//! The layout is chunky's preset `stm32g0b1ce`. The swap, the trial and the way
//! back are embassy-boot's through `chunky_swap`. The rules here are the ones it leaves to the board: when to give up
//! and go to the STM32 ROM bootloader.

use chunky::FlashGeometry;
use chunky::chips::{STM32G0B1CE, STM32G0B1CE_LAYOUT};
use chunky::descriptor::{DESCRIPTOR_LEN, ImageError};

use crate::fault::{FaultRecord, Outcome, Refusal, StartFault};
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

/// The verified image in the slot that runs, as `chunky_swap::boot` left it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// It runs for the first time: the next reset brings the one before it back, unless the image confirms itself.
    Trial,
    /// The image from before an update that did not confirm, brought back by this start.
    BroughtBack,
    /// It was confirmed in an earlier run.
    Settled,
}

/// What a start does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Start the application.
    Start,
    /// Reset, and check the slot again.
    CheckAgain,
    /// Go to the STM32 ROM bootloader, which installs firmware over USB.
    Rom,
}

/// What a start does, and what it writes before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Next {
    /// The boot word to write.
    pub word: BootWord,
    /// The fault record to write. `None` leaves the register as it is.
    pub record: Option<FaultRecord>,
    /// Where the start goes.
    pub decision: Decision,
}

/// What a start does by the boot word and the fault record it found, and by its check of the slot.
///
/// One failed check proves nothing: the supply may have been low while the flash was read. The slot is given up only
/// after [`BOOT_LOOP_LIMIT`] failed checks in a row, each after a reset.
///
/// Every start of the application is counted, and the application clears the count once it is healthy. Another image
/// than the last time starts with a count of its own. A confirmed image that never became healthy in
/// [`BOOT_LOOP_LIMIT`] starts cannot go back: the other slot may hold half a download by then.
///
/// A request for the ROM bootloader is not looked at here: it is carried out before the slots are.
pub const fn decide(
    word: BootWord,
    record: Option<FaultRecord>,
    checked: Result<Slot, StartFault>,
) -> Next {
    let starts = match checked {
        Err(fault) => return check_failed(word, record, fault),
        Ok(Slot::Trial | Slot::BroughtBack) => 0,
        Ok(Slot::Settled) => word.unhealthy_boots,
    };
    if starts >= BOOT_LOOP_LIMIT {
        return give_up(StartFault::NeverHealthy);
    }
    Next {
        word: BootWord {
            rom_request: false,
            unhealthy_boots: starts + 1,
            ..word
        },
        // ends the row of failed checks, and keeps why they failed for the application's report
        record: match record {
            Some(FaultRecord {
                fault,
                outcome: Outcome::CheckAgain(_),
            }) => Some(FaultRecord {
                fault,
                outcome: Outcome::Passed,
            }),
            _ => None,
        },
        decision: Decision::Start,
    }
}

const fn check_failed(word: BootWord, record: Option<FaultRecord>, fault: StartFault) -> Next {
    let failed = match record {
        Some(FaultRecord {
            outcome: Outcome::CheckAgain(before),
            ..
        }) => before.saturating_add(1),
        _ => 1,
    };
    if failed >= BOOT_LOOP_LIMIT {
        return give_up(fault);
    }
    Next {
        word,
        record: Some(FaultRecord {
            fault,
            outcome: Outcome::CheckAgain(failed),
        }),
        decision: Decision::CheckAgain,
    }
}

const fn give_up(fault: StartFault) -> Next {
    Next {
        word: BootWord::rescue(),
        record: Some(FaultRecord {
            fault,
            outcome: Outcome::Rom,
        }),
        decision: Decision::Rom,
    }
}

/// The fault of a slot whose image was refused. `last_error` is the offset of the last flash error.
pub const fn refused(reason: ImageError, last_error: u32) -> StartFault {
    StartFault::Refused(match reason {
        ImageError::Unreadable => return StartFault::Unreadable { offset: last_error },
        ImageError::Flash => return StartFault::Flash { offset: last_error },
        ImageError::BadMagic => Refusal::BadMagic,
        ImageError::BadFormat => Refusal::BadFormat,
        ImageError::Reserved => Refusal::Reserved,
        ImageError::WrongProduct => Refusal::WrongProduct,
        ImageError::GeometryMismatch => Refusal::GeometryMismatch,
        ImageError::BadLength => Refusal::BadLength,
        ImageError::WrongScheme => Refusal::WrongScheme,
        ImageError::BadSignature => Refusal::BadSeal,
        ImageError::RolledBack => Refusal::RolledBack,
        ImageError::HashMismatch => Refusal::HashMismatch,
    })
}
