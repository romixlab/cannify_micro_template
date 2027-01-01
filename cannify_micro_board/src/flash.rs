//! The flash: each program erases and writes only the ranges that are its own ([`Writable`]).
//!
//! embassy-stm32's driver is not used. On the STM32G0B1 it waits for BSY1 only, and BSY2 stands for bank 2. RM0444
//! (3.7.5) says a write of FLASH_CR while CFGBSY is set causes a HardFault.

use core::cell::RefCell;
use core::marker::PhantomData;
use core::ops::Range;

use embassy_stm32::pac::FLASH;
use embassy_stm32::{Peri, peripherals};
use embedded_storage::nor_flash::{
    ErrorType, NorFlash, NorFlashError, NorFlashErrorKind, ReadNorFlash,
};

use crate::watchdog;

/// Where the flash is mapped.
pub const FLASH_START: u32 = 0x0800_0000;
/// Bytes of flash.
pub const FLASH_LEN: u32 = 512 * 1024;
/// An erase page.
pub const PAGE_LEN: u32 = 2048;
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

/// The parts of the flash that a program may change.
pub trait Writable {
    /// Offsets from the start of the flash. An erase or a write has to lie in one of them.
    const RANGES: &'static [Range<u32>];
}

/// The whole flash of the chip, offsets from its start, writable where `W` says so.
pub struct ChipFlash<W> {
    _peripheral: Peri<'static, peripherals::FLASH>,
    _writable: PhantomData<W>,
}

/// Why a flash operation failed.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum FlashError {
    /// An erase or a write outside the writable ranges, or a read outside the flash.
    OutOfBounds,
    /// Not on a page or a double word.
    NotAligned,
    /// The controller reported these flags of FLASH_SR.
    Controller(u32),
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

impl<W: Writable> ChipFlash<W> {
    /// Takes the flash.
    pub fn new(peripheral: Peri<'static, peripherals::FLASH>) -> Self {
        Self {
            _peripheral: peripheral,
            _writable: PhantomData,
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
            // SAFETY: `at` is a double word of a writable range (`NorFlash::write` checks it), where no code and no
            // data of this program lies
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

/// Whether the program may change `from..to`.
fn check_writable<W: Writable>(from: u32, to: u32) -> Result<(), FlashError> {
    let is_inside = |range: &Range<u32>| from >= range.start && to <= range.end;
    if from > to || !W::RANGES.iter().any(is_inside) {
        return Err(FlashError::OutOfBounds);
    }
    Ok(())
}

impl<W> ErrorType for ChipFlash<W> {
    type Error = FlashError;
}

impl<W: Writable> ReadNorFlash for ChipFlash<W> {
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

impl<W: Writable> NorFlash for ChipFlash<W> {
    const WRITE_SIZE: usize = DOUBLE_WORD_LEN;
    const ERASE_SIZE: usize = PAGE_LEN as usize;

    fn erase(&mut self, from: u32, to: u32) -> Result<(), FlashError> {
        check_writable::<W>(from, to)?;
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
        check_writable::<W>(offset, u32::try_from(end).unwrap_or(u32::MAX))?;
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
pub struct Watched<F>(pub F);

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

/// A flash that several owners use in turn: each call borrows it for its own time.
pub struct Shared<F: 'static>(&'static RefCell<F>);

impl<F> Shared<F> {
    /// One more handle on `flash`.
    pub fn new(flash: &'static RefCell<F>) -> Self {
        Self(flash)
    }
}

impl<F> Clone for Shared<F> {
    fn clone(&self) -> Self {
        Self(self.0)
    }
}

impl<F: ErrorType> ErrorType for Shared<F> {
    type Error = F::Error;
}

impl<F: ReadNorFlash> ReadNorFlash for Shared<F> {
    const READ_SIZE: usize = F::READ_SIZE;

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), F::Error> {
        self.0.borrow_mut().read(offset, bytes)
    }

    fn capacity(&self) -> usize {
        self.0.borrow().capacity()
    }
}

impl<F: NorFlash> NorFlash for Shared<F> {
    const WRITE_SIZE: usize = F::WRITE_SIZE;
    const ERASE_SIZE: usize = F::ERASE_SIZE;

    fn erase(&mut self, from: u32, to: u32) -> Result<(), F::Error> {
        self.0.borrow_mut().erase(from, to)
    }

    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), F::Error> {
        self.0.borrow_mut().write(offset, bytes)
    }
}
