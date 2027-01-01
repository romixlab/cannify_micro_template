//! The start decision of the B129A's bootloader, and what the bootloader and its application agree on.
//!
//! The two programs share one word in a backup register, [`BootWord`]. The bootloader counts every start of the
//! application in it, and the application clears the count once it works ([`BootWord::healthy`]). An application that
//! wants to be updated sets the request in it ([`BootWord::reboot`] with [`Reboot::Rom`]) and resets.
//!
//! [`decide`] and [`word_after`] are plain functions on what the bootloader found, so they are tested on a PC.
#![no_std]

#[cfg(feature = "app")]
pub mod app;
#[cfg(feature = "swap")]
pub mod swap;

pub use bedrock_rom_boot::g0::ROM_BOOTLOADER;
pub use bedrock_rom_boot::{BOOT_LOOP_LIMIT, BootWord, Reboot};

/// The product number an image must carry to be installed on this board.
pub const PRODUCT_ID: u32 = 0x0B12_9001;
/// The product's name, as `ww_dfu::UpdateNode::node` tells it.
pub const PRODUCT: &str = "B129A CANnify Micro HV Pico-Lock";

/// Where the main RAM starts.
const RAM_START: u32 = 0x2000_0000;
/// Bytes of main RAM.
const RAM_LEN: u32 = 144 * 1024;

/// What the bootloader found in the application's slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Image {
    /// The whole slot was hashed, and it holds an image for this board.
    Verified,
    /// The slot holds no valid image, or it could not be read.
    Missing,
}

/// Whether a host called the board while the bootloader listened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Call {
    /// A host asked the board to stay in the bootloader.
    Heard,
    /// Nobody asked.
    NotHeard,
}

/// RCC_CSR of the STM32G0: the power came on (PWRRSTF).
const POWER_ON: u32 = 1 << 27;
/// RCC_CSR of the STM32G0: a reset by the option bytes, software, a watchdog or a low-power mode.
const OTHER_RESET: u32 = 1 << 25 | 1 << 28 | 1 << 29 | 1 << 30 | 1 << 31;

/// The boot word of this start, out of the backup register `raw` and the reset flags `rcc_csr`.
///
/// The register keeps its value over a dip of the supply that resets the chip, so the word of a run that lost its power
/// is dropped here: that run did not crash. The flags add up until somebody clears them, so a power-on counts only while
/// it is the only cause.
pub const fn word_found(raw: u32, rcc_csr: u32) -> BootWord {
    if rcc_csr & POWER_ON != 0 && rcc_csr & OTHER_RESET == 0 {
        return BootWord::from_word(0);
    }
    BootWord::from_word(raw)
}

/// What a start does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Start the application.
    Start,
    /// Stay in the bootloader.
    Stay(Reason),
}

/// Why the board stays in the bootloader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// There is no valid image to start.
    NoImage,
    /// The application asked for it.
    Requested,
    /// The application started [`BOOT_LOOP_LIMIT`] times and never became healthy.
    BootLoop,
    /// A host called while the bootloader listened.
    Called,
}

/// Whether this start runs the application, by the boot word as it was found, the slot and the host's call.
pub const fn decide(word: BootWord, image: Image, call: Call) -> Decision {
    match (image, call) {
        (Image::Missing, _) => Decision::Stay(Reason::NoImage),
        (Image::Verified, _) if word.rom_request => Decision::Stay(Reason::Requested),
        (Image::Verified, _) if word.unhealthy_boots >= BOOT_LOOP_LIMIT => {
            Decision::Stay(Reason::BootLoop)
        }
        (Image::Verified, Call::Heard) => Decision::Stay(Reason::Called),
        (Image::Verified, Call::NotHeard) => Decision::Start,
    }
}

/// The boot word to write before `decision` is carried out.
///
/// A start is counted. A request is taken, so the next reset starts the application again. The count of a boot loop
/// stays, so a reset alone does not start a broken application.
pub const fn word_after(word: BootWord, decision: Decision) -> BootWord {
    match decision {
        Decision::Start => BootWord {
            unhealthy_boots: word.unhealthy_boots.saturating_add(1),
            ..word
        },
        Decision::Stay(_) => word.take_request(),
    }
}

/// The boot word after a host ended the bootloader's work: the application gets all its starts again.
pub const fn word_released(word: BootWord) -> BootWord {
    word.take_request().healthy()
}

/// The first two words of an image: its initial stack pointer and its reset handler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Vectors {
    /// The initial stack pointer.
    pub stack: u32,
    /// The address of the reset handler, with the Thumb bit.
    pub reset: u32,
}

impl Vectors {
    /// Whether a program with these vectors can start from code in `code_start..code_end`.
    ///
    /// It refuses an image that was linked for another address: its hash is right, but it cannot run here.
    pub const fn can_start(self, code_start: u32, code_end: u32) -> bool {
        let stack_in_ram = self.stack > RAM_START && self.stack <= RAM_START + RAM_LEN;
        let entry = self.reset & !1;
        let thumb = self.reset & 1 == 1;
        stack_in_ram
            && self.stack.is_multiple_of(8)
            && thumb
            && entry >= code_start
            && entry < code_end
    }
}
