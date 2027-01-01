//! Why the swap bootloader could not start the application: one word that survives a reset.
//!
//! It is in backup register `TAMP_BKP3R`, beside the boot word. A reset by software keeps it, also the one into the
//! STM32 ROM bootloader; a power loss clears it. A probe reads it at 0x4000B10C, the application adds it to its
//! last-reset report.
//!
//! | bits  | field                                                                                       |
//! |-------|---------------------------------------------------------------------------------------------|
//! | 31:20 | `0xB12`, the tag                                                                            |
//! | 19:18 | the [`StartFault`]: 0 unreadable, 1 refused, 2 flash error, 3 never healthy                 |
//! | 17:16 | the [`Outcome`]: 0 passed later, 1 or 2 failed checks in a row, 3 ROM bootloader            |
//! | 15:0  | unreadable and flash error: offset in the flash / 8; refused: number of the [`Refusal`]     |

use core::fmt;

use crate::BOOT_LOOP_LIMIT;

/// The tag of a valid word. ES0548 2.2.11: after a short power loss the register can hold random values.
const TAG: u32 = 0xB12;
/// The smallest unit of the flash with an address of its own: a double word, with its ECC.
const DOUBLE_WORD_LEN: u32 = 8;
/// The field of [`Outcome::Rom`].
const OUTCOME_ROM: u8 = 3;

const _: () = assert!(
    BOOT_LOOP_LIMIT <= OUTCOME_ROM,
    "the failed checks before the last one fit into two bits"
);

/// Why an image was refused. The numbers are those in the word, and never change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Refusal {
    /// No descriptor: an empty slot, or a program that was not sealed.
    BadMagic = 1,
    /// A descriptor of an unknown format.
    BadFormat = 2,
    /// Reserved bytes of the descriptor are not zero.
    Reserved = 3,
    /// Made for another product.
    WrongProduct = 4,
    /// Built for another flash layout.
    GeometryMismatch = 5,
    /// The length is not the one of the slot.
    BadLength = 6,
    /// Sealed in another way than this board accepts.
    WrongScheme = 7,
    /// The seal of the descriptor does not check.
    BadSeal = 8,
    /// The security counter is below the version floor.
    RolledBack = 9,
    /// The image does not match its hash.
    HashMismatch = 10,
    /// The image is complete, but linked for another address.
    WrongVectors = 11,
}

impl Refusal {
    const ALL: [Self; 11] = [
        Self::BadMagic,
        Self::BadFormat,
        Self::Reserved,
        Self::WrongProduct,
        Self::GeometryMismatch,
        Self::BadLength,
        Self::WrongScheme,
        Self::BadSeal,
        Self::RolledBack,
        Self::HashMismatch,
        Self::WrongVectors,
    ];

    const fn text(self) -> &'static str {
        match self {
            Self::BadMagic => "no sealed image",
            Self::BadFormat => "unknown descriptor format",
            Self::Reserved => "reserved bytes set",
            Self::WrongProduct => "image of another product",
            Self::GeometryMismatch => "image for another layout",
            Self::BadLength => "wrong image length",
            Self::WrongScheme => "wrong kind of seal",
            Self::BadSeal => "broken seal",
            Self::RolledBack => "below the version floor",
            Self::HashMismatch => "hash mismatch",
            Self::WrongVectors => "linked for another address",
        }
    }
}

/// Why a start could not run the application.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartFault {
    /// A double word of the image has an ECC error that cannot be corrected.
    Unreadable {
        /// Its offset from the start of the flash.
        offset: u32,
    },
    /// The slot holds no image that can start.
    Refused(Refusal),
    /// An erase, a write or a read failed.
    Flash {
        /// Where the last one that failed began, from the start of the flash. 0 when none is known: the bootloader
        /// itself is there.
        offset: u32,
    },
    /// A confirmed image started [`BOOT_LOOP_LIMIT`] times and never became healthy.
    NeverHealthy,
}

/// What came after the fault.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// A later check passed: the slot was intact.
    Passed,
    /// So many checks in a row failed, fewer than [`BOOT_LOOP_LIMIT`]: another one follows after a reset.
    CheckAgain(u8),
    /// The bootloader gave up and went to the STM32 ROM bootloader.
    Rom,
}

/// The last fault and what came after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FaultRecord {
    /// Why the application was not started.
    pub fault: StartFault,
    /// What came after it.
    pub outcome: Outcome,
}

impl FaultRecord {
    /// The record in the register. `None` when it holds none: after a power-on, or random values.
    pub fn from_word(word: u32) -> Option<Self> {
        if word >> 20 != TAG {
            return None;
        }
        let detail = word & 0xFFFF;
        let offset = detail * DOUBLE_WORD_LEN;
        let fault = match (word >> 18) & 0b11 {
            0 => StartFault::Unreadable { offset },
            1 => StartFault::Refused(
                Refusal::ALL
                    .into_iter()
                    .find(|refusal| *refusal as u32 == detail)?,
            ),
            2 => StartFault::Flash { offset },
            _ => StartFault::NeverHealthy,
        };
        let outcome = match ((word >> 16) & 0b11) as u8 {
            0 => Outcome::Passed,
            OUTCOME_ROM => Outcome::Rom,
            failed => Outcome::CheckAgain(failed),
        };
        Some(Self { fault, outcome })
    }

    /// The word to write to the register.
    pub const fn word(self) -> u32 {
        let (kind, detail) = match self.fault {
            StartFault::Unreadable { offset } => (0, offset / DOUBLE_WORD_LEN),
            StartFault::Refused(refusal) => (1, refusal as u32),
            StartFault::Flash { offset } => (2, offset / DOUBLE_WORD_LEN),
            StartFault::NeverHealthy => (3, 0),
        };
        let outcome = match self.outcome {
            Outcome::Passed => 0,
            Outcome::CheckAgain(failed) => failed as u32 & 0b11,
            Outcome::Rom => OUTCOME_ROM as u32,
        };
        TAG << 20 | kind << 18 | outcome << 16 | (detail & 0xFFFF)
    }
}

/// Longest text of [`write_report`] in bytes, the bound of the message in a last-reset report.
pub const REPORT_LEN_MAX: usize = 128;

/// Writes the message of a last-reset report: the record, then the message of a crash, cut at [`REPORT_LEN_MAX`].
///
/// It does not format with `core::fmt`, which takes more of the slot of the firmware.
///
/// # Errors
///
/// When `out` takes less than [`REPORT_LEN_MAX`] bytes.
pub fn write_report(out: &mut impl fmt::Write, record: FaultRecord, crash: &str) -> fmt::Result {
    let mut digits = [0; OFFSET_TEXT_LEN];
    let (fault, offset) = match record.fault {
        StartFault::Unreadable { offset } => ("image unreadable at ", hex(offset, &mut digits)),
        StartFault::Refused(refusal) => (refusal.text(), ""),
        StartFault::Flash { offset } => ("flash error at ", hex(offset, &mut digits)),
        StartFault::NeverHealthy => ("image never healthy", ""),
    };
    let outcome = match record.outcome {
        Outcome::Passed => ", a later check passed",
        Outcome::CheckAgain(_) => ", checking again",
        Outcome::Rom => ", went to the ROM bootloader",
    };
    let separator = if crash.is_empty() { "" } else { "; " };
    let mut room = REPORT_LEN_MAX;
    for text in ["bootloader: ", fault, offset, outcome, separator, crash] {
        // not `text[..end]`: its panic brings 5 KB of Unicode tables into the firmware
        let text = text
            .get(..text.floor_char_boundary(room))
            .unwrap_or_default();
        out.write_str(text)?;
        room -= text.len();
    }
    Ok(())
}

/// `0x` and the five digits of an offset in the 512 KB of flash.
const OFFSET_TEXT_LEN: usize = 7;

/// `offset` as `0x04000`.
fn hex(offset: u32, text: &mut [u8; OFFSET_TEXT_LEN]) -> &str {
    *text = *b"0x00000";
    let mut rest = offset;
    for digit in text[2..].iter_mut().rev() {
        *digit = b"0123456789abcdef"[(rest & 0xF) as usize];
        rest >>= 4;
    }
    core::str::from_utf8(text).unwrap_or("")
}
