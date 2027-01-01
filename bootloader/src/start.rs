//! The boot word, and the way into the application.
//!
//! The application starts from a chip that is as after a reset: the bootloader leaves an order in RAM and resets, and
//! [`run_ordered_application`] carries it out first thing, before any clock or peripheral is set up.

use core::cell::UnsafeCell;
use core::mem::MaybeUninit;

use cannify_micro_board::clock;
use cannify_micro_boot::BootWord;
use cortex_m::peripheral::SCB;
use embassy_stm32::pac::{RCC, TAMP};

use crate::watchdog;

/// The order to start the application, and its complement. RAM is random after a power-on.
const ORDER: [u32; 2] = [0xB129_A60D, !0xB129_A60D];
/// The backup register of the boot word, as `bedrock_rom_boot` has it for the STM32G0.
const BOOT_WORD_REGISTER: usize = 4;

/// Two words of RAM that keep their value over a reset by software.
#[repr(transparent)]
struct Retained(UnsafeCell<MaybeUninit<[u32; 2]>>);

// SAFETY: only the main thread uses it; no interrupt handler does
unsafe impl Sync for Retained {}

impl Retained {
    fn read(&self) -> [u32; 2] {
        // SAFETY: valid and aligned, and every bit pattern is a value; a volatile read of RAM that nothing wrote
        // returns what is there
        unsafe { self.0.get().cast::<[u32; 2]>().read_volatile() }
    }

    fn write(&self, words: [u32; 2]) {
        // SAFETY: valid and aligned, and nothing else uses it meanwhile
        unsafe { self.0.get().cast::<[u32; 2]>().write_volatile(words) }
    }
}

/// The start-up code does not clear `.uninit`.
#[unsafe(link_section = ".uninit.start_order")]
static START_ORDER: Retained = Retained(UnsafeCell::new(MaybeUninit::uninit()));

/// Starts the application at `app_start` when the last run of the bootloader ordered it; returns otherwise. Call it
/// first in main.
///
/// # Safety
///
/// `app_start` is the vector table of the program that the bootloader verified before [`order_application`].
pub(crate) unsafe fn run_ordered_application(app_start: u32) {
    let found = START_ORDER.read();
    START_ORDER.write([0; 2]);
    // only a reset by software leaves the order as it was written
    if found != ORDER || !RCC.csr().read().sftrstf() {
        return;
    }
    watchdog::start();
    // SAFETY: the caller vouches for the vector table. No interrupt is on, and no peripheral but the watchdog is set up.
    unsafe {
        (*SCB::PTR).vtor.write(app_start);
        cortex_m::asm::dsb();
        cortex_m::asm::bootload(app_start as *const u32)
    }
}

/// Resets into the application. The slot has to be verified, and the boot word written.
pub(crate) fn order_application() -> ! {
    START_ORDER.write(ORDER);
    reset()
}

/// Resets the chip.
pub(crate) fn reset() -> ! {
    SCB::sys_reset()
}

/// The boot word. Read it before embassy's init, which can clear the backup registers with the clock of the RTC.
pub(crate) fn read_word() -> BootWord {
    clock::enable_backup_registers();
    BootWord::from_word(TAMP.bkpr(BOOT_WORD_REGISTER).read().bkp())
}

/// Writes the boot word.
pub(crate) fn write_word(word: BootWord) {
    clock::enable_backup_registers();
    TAMP.bkpr(BOOT_WORD_REGISTER)
        .write(|w| w.set_bkp(word.word()));
}
