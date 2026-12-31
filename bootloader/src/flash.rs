//! The flash: only the application's slot and the progress record can be erased and written.
//!
//! embassy-stm32's driver is not used. On the STM32G0B1 it waits for BSY1 only, and most of the slot is in bank 2,
//! which BSY2 stands for. RM0444 (3.7.5) says a write of FLASH_CR while CFGBSY is set causes a HardFault.

use embassy_stm32::pac::FLASH;
use embassy_stm32::{Peri, peripherals};
use embedded_storage::nor_flash::{
    ErrorType, NorFlash, NorFlashError, NorFlashErrorKind, ReadNorFlash,
};

use crate::layout::{FLASH_LEN, FLASH_START, PAGE_LEN, WRITABLE_END, WRITABLE_START};
use crate::watchdog;

/// What is programmed at once.
const DOUBLE_WORD_LEN: usize = 8;
/// Pages of a flash bank.
const BANK_PAGES: u32 = 128;
/// FLASH_SR: OPERR, PROGERR, WRPERR, PGAERR, SIZERR, PGSERR, MISSERR and FASTERR.
const ERROR_FLAGS: u32 = 0x3FA;
/// FLASH_SR: EOP.
const DONE_FLAG: u32 = 0x1;
/// The keys that open FLASH_CR (RM0444 "Unlocking the flash memory").
const KEYS: [u32; 2] = [0x4567_0123, 0xCDEF_89AB];

/// The whole flash of the chip, offsets from its start.
pub(crate) struct ChipFlash {
    _peripheral: Peri<'static, peripherals::FLASH>,
}

/// Why a flash operation failed.
#[derive(Clone, Copy, Debug)]
pub(crate) enum FlashError {
    /// An erase or a write outside the slot and the progress record, or a read outside the flash.
    OutOfBounds,
    /// Not on a page or a double word.
    NotAligned,
    /// The controller reported these flags of FLASH_SR.
    Controller(#[expect(dead_code, reason = "for a debugger")] u32),
}

impl NorFlashError for FlashError {
    fn kind(&self) -> NorFlashErrorKind {
        match self {
            FlashError::OutOfBounds => NorFlashErrorKind::OutOfBounds,
            FlashError::NotAligned => NorFlashErrorKind::NotAligned,
            FlashError::Controller(_) => NorFlashErrorKind::Other,
        }
    }
}

impl ChipFlash {
    /// Takes the flash.
    pub(crate) fn new(peripheral: Peri<'static, peripherals::FLASH>) -> Self {
        Self {
            _peripheral: peripheral,
        }
    }
}

/// FLASH_CR open for as long as this lives.
struct Unlocked;

impl Unlocked {
    fn new() -> Self {
        wait_idle();
        if FLASH.cr().read().lock() {
            for key in KEYS {
                FLASH.keyr().write_value(key);
            }
        }
        Self
    }

    /// Erases page `page` of the flash, 0 to 255.
    fn erase_page(&mut self, page: u32) -> Result<(), FlashError> {
        let in_bank_2 = page >= BANK_PAGES;
        clear_flags();
        cortex_m::interrupt::free(|_| {
            FLASH.cr().modify(|w| {
                w.set_per(true);
                w.set_bker(in_bank_2);
                w.set_pnb((page % BANK_PAGES) as u8);
            });
            FLASH.cr().modify(|w| w.set_strt(true));
        });
        wait_idle();
        let result = outcome();
        FLASH.cr().modify(|w| w.set_per(false));
        result
    }

    /// Programs the double word at `offset`, which is checked and aligned.
    fn program(&mut self, offset: u32, bytes: [u8; DOUBLE_WORD_LEN]) -> Result<(), FlashError> {
        let [a, b, c, d, e, f, g, h] = bytes;
        let at = (FLASH_START + offset) as *mut u32;
        clear_flags();
        FLASH.cr().modify(|w| w.set_pg(true));
        cortex_m::interrupt::free(|_| {
            // SAFETY: `at` is a double word of the slot or of the progress record (`NorFlash::write` checks it),
            // where no code and no data of this program lies
            unsafe {
                at.write_volatile(u32::from_le_bytes([a, b, c, d]));
                at.add(1).write_volatile(u32::from_le_bytes([e, f, g, h]));
            }
        });
        wait_idle();
        let result = outcome();
        FLASH.cr().modify(|w| w.set_pg(false));
        result
    }
}

impl Drop for Unlocked {
    fn drop(&mut self) {
        FLASH.cr().modify(|w| w.set_lock(true));
    }
}

/// Waits for the end of an operation in either bank. An operation takes 40 ms at most, the watchdog ends a longer one.
fn wait_idle() {
    loop {
        let status = FLASH.sr().read();
        if !status.bsy() && !status.bsy2() && !status.cfgbsy() {
            return;
        }
    }
}

fn clear_flags() {
    FLASH.sr().write(|w| w.0 = ERROR_FLAGS | DONE_FLAG);
}

fn outcome() -> Result<(), FlashError> {
    match FLASH.sr().read().0 & ERROR_FLAGS {
        0 => Ok(()),
        flags => Err(FlashError::Controller(flags)),
    }
}

/// Whether this program may change `from..to`.
fn check_writable(from: u32, to: u32) -> Result<(), FlashError> {
    if from > to || from < WRITABLE_START || to > WRITABLE_END {
        return Err(FlashError::OutOfBounds);
    }
    Ok(())
}

impl ErrorType for ChipFlash {
    type Error = FlashError;
}

impl ReadNorFlash for ChipFlash {
    const READ_SIZE: usize = 1;

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), FlashError> {
        if u64::from(offset) + bytes.len() as u64 > u64::from(FLASH_LEN) {
            return Err(FlashError::OutOfBounds);
        }
        let at = (FLASH_START + offset) as *const u8;
        for (i, byte) in bytes.iter_mut().enumerate() {
            // SAFETY: inside the mapped flash, checked above
            *byte = unsafe { at.add(i).read_volatile() };
        }
        Ok(())
    }

    fn capacity(&self) -> usize {
        FLASH_LEN as usize
    }
}

impl NorFlash for ChipFlash {
    const WRITE_SIZE: usize = DOUBLE_WORD_LEN;
    const ERASE_SIZE: usize = PAGE_LEN as usize;

    fn erase(&mut self, from: u32, to: u32) -> Result<(), FlashError> {
        check_writable(from, to)?;
        if !from.is_multiple_of(PAGE_LEN) || !to.is_multiple_of(PAGE_LEN) {
            return Err(FlashError::NotAligned);
        }
        let mut flash = Unlocked::new();
        for page in from / PAGE_LEN..to / PAGE_LEN {
            watchdog::feed();
            flash.erase_page(page)?;
        }
        Ok(())
    }

    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), FlashError> {
        let end = u64::from(offset) + bytes.len() as u64;
        check_writable(offset, u32::try_from(end).unwrap_or(u32::MAX))?;
        let (double_words, rest) = bytes.as_chunks::<DOUBLE_WORD_LEN>();
        if !offset.is_multiple_of(DOUBLE_WORD_LEN as u32) || !rest.is_empty() {
            return Err(FlashError::NotAligned);
        }
        let mut flash = Unlocked::new();
        for (at, double_word) in (offset..).step_by(DOUBLE_WORD_LEN).zip(double_words) {
            flash.program(at, *double_word)?;
        }
        Ok(())
    }
}

/// A flash that feeds the watchdog at every access: a check of the whole slot takes seconds, and each of its loops
/// ends with the slot.
pub(crate) struct Watched<F>(pub(crate) F);

impl<F: ErrorType> ErrorType for Watched<F> {
    type Error = F::Error;
}

impl<F: ReadNorFlash> ReadNorFlash for Watched<F> {
    const READ_SIZE: usize = F::READ_SIZE;

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), F::Error> {
        watchdog::feed();
        self.0.read(offset, bytes)
    }

    fn capacity(&self) -> usize {
        self.0.capacity()
    }
}

impl<F: NorFlash> NorFlash for Watched<F> {
    const WRITE_SIZE: usize = F::WRITE_SIZE;
    const ERASE_SIZE: usize = F::ERASE_SIZE;

    fn erase(&mut self, from: u32, to: u32) -> Result<(), F::Error> {
        watchdog::feed();
        self.0.erase(from, to)
    }

    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), F::Error> {
        watchdog::feed();
        self.0.write(offset, bytes)
    }
}
