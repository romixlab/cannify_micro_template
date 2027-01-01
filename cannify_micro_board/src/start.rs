//! The boot word, the fault record, and the way into the application.
//!
//! The application starts from a chip that is as after a reset: the bootloader leaves an order in RAM and resets, and
//! [`run_ordered_application`] carries it out first thing, before any clock or peripheral is set up.

use core::cell::UnsafeCell;
use core::mem::MaybeUninit;

use cannify_micro_boot::fault::FaultRecord;
use cannify_micro_boot::{BootWord, ROM_BOOTLOADER};
use cortex_m::peripheral::SCB;
use embassy_stm32::pac::{RCC, TAMP};

use crate::{clock, watchdog};

/// The order to start the application, and its complement. RAM is random after a power-on.
const ORDER: [u32; 2] = [0xB129_A60D, !0xB129_A60D];
/// The order to start the STM32 ROM bootloader, and its complement.
const ROM_ORDER: [u32; 2] = [0xB129_A307, !0xB129_A307];
/// The backup register of the boot word, as `bedrock_rom_boot` has it for the STM32G0.
const BOOT_WORD_REGISTER: usize = 4;
/// The backup register of the fault record. The ones below it hold the firmware's counters (BKPSRAM in its memory.x).
const FAULT_REGISTER: usize = 3;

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
pub unsafe fn run_ordered_application(app_start: u32) {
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

/// Starts the STM32 ROM bootloader when the last run ordered it; returns otherwise. Call it before
/// [`run_ordered_application`], which drops every order.
pub fn run_ordered_rom() {
    if START_ORDER.read() != ROM_ORDER || !RCC.csr().read().sftrstf() {
        return;
    }
    START_ORDER.write([0; 2]);
    let rom = ROM_BOOTLOADER;
    // SAFETY: the vector table of the ROM, which sets up the rest. The chip is as after a reset: no clock, peripheral,
    // interrupt or watchdog was set up in this run.
    unsafe {
        (*SCB::PTR).vtor.write(rom);
        cortex_m::asm::dsb();
        cortex_m::asm::bootload(rom as *const u32)
    }
}

/// Resets into the STM32 ROM bootloader, which installs firmware over USB.
pub fn order_rom() -> ! {
    START_ORDER.write(ROM_ORDER);
    reset()
}

/// Resets into the application. The slot has to be verified, and the boot word written.
pub fn order_application() -> ! {
    START_ORDER.write(ORDER);
    reset()
}

/// Resets the chip.
pub fn reset() -> ! {
    SCB::sys_reset()
}

/// The boot word. Read it before embassy's init, which can clear the backup registers with the clock of the RTC.
pub fn read_word() -> BootWord {
    clock::enable_backup_registers();
    BootWord::from_word(TAMP.bkpr(BOOT_WORD_REGISTER).read().bkp())
}

/// Writes the boot word.
pub fn write_word(word: BootWord) {
    clock::enable_backup_registers();
    TAMP.bkpr(BOOT_WORD_REGISTER)
        .write(|w| w.set_bkp(word.word()));
}

/// Why an earlier start could not run the application. Read it before embassy's init, as the boot word.
pub fn read_fault() -> Option<FaultRecord> {
    clock::enable_backup_registers();
    FaultRecord::from_word(TAMP.bkpr(FAULT_REGISTER).read().bkp())
}

/// Writes the fault record. `None` forgets it.
pub fn write_fault(record: Option<FaultRecord>) {
    clock::enable_backup_registers();
    TAMP.bkpr(FAULT_REGISTER)
        .write(|w| w.set_bkp(record.map_or(0, FaultRecord::word)));
}
