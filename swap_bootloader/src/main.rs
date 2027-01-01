//! The swap bootloader of the B129A (STM32G0B1CE). README.md explains it to a user.
//!
//! It has no link: the application receives the update while it runs. One run goes like this:
//! [`start::run_ordered_application`] starts the application when the run before verified it. Otherwise
//! `chunky_swap::boot` verifies, swaps or goes back, and `cannify_micro_boot::swap::decide` says what is started.
#![no_std]
#![no_main]

use core::cell::RefCell;
use core::ops::Range;
use core::panic::PanicInfo;

use cannify_micro_board::flash::{ChipFlash, FLASH_START, PAGE_LEN, Watched, Writable};
use cannify_micro_board::{clock, start, watchdog};
use cannify_micro_boot::swap::{APP_CODE_END, APP_START, Decision, GEOMETRY, Slot, decide};
use cannify_micro_boot::{PRODUCT_ID, Vectors};
use chunky::descriptor::Trust;
use chunky::{BootBackend, BootState, Part};
use chunky_swap::{BootConfig, BootOutcome, SwapUpdater, boot};
use cortex_m_rt::{ExceptionFrame, entry, exception};
use embedded_storage::nor_flash::ReadNorFlash;
use static_cell::ConstStaticCell;
use ww_ecc_flash::{EccSafeFlash, EccStrictFlash};

/// What this program may erase and write: everything of the two slots, from the swap state to the end of the second
/// one. Its own pages are before it and the settings after it.
struct Slots;

impl Writable for Slots {
    #[expect(
        clippy::single_range_in_vec_init,
        reason = "a list of ranges, with one in it"
    )]
    const RANGES: &'static [Range<u32>] =
        &[GEOMETRY.state.offset..GEOMETRY.dfu.offset + GEOMETRY.dfu.len];
}

const _: () = assert!(GEOMETRY.erase == PAGE_LEN, "the chip erases pages of 2 KB");

/// The flash of this program.
type Flash = Watched<EccStrictFlash<ChipFlash<Slots>>>;
/// A partition of it.
type Partition<'a> = Part<'a, Flash>;

/// Scratch of the checks and of the swap, a page.
static BUFFER: ConstStaticCell<[u8; GEOMETRY.chunk as usize]> =
    ConstStaticCell::new([0; GEOMETRY.chunk as usize]);

#[entry]
fn main() -> ! {
    // first: each returns only when the last run did not order it
    start::run_ordered_rom();
    // SAFETY: an order is given only after the whole slot and its vectors were verified
    unsafe { start::run_ordered_application(APP_START) };
    let word = start::read_word();
    if word.rom_request {
        start::write_word(word.take_request());
        start::order_rom()
    }
    watchdog::start();
    let p = embassy_stm32::init(clock::config());
    clock::enable_prefetch();

    // SAFETY: the offsets of `ChipFlash` start at FLASH_START, where the flash is mapped
    let flash = unsafe { EccSafeFlash::new_strict(ChipFlash::new(p.FLASH), FLASH_START) };
    let flash = RefCell::new(Watched(flash));
    let Some(slot) = settle(&flash, BUFFER.take()) else {
        // the flash failed, nothing is known: try again, and give up after as many runs as for a boot loop
        start::write_word(decide(word, Slot::Settled).0);
        start::reset()
    };
    let can_start = can_start(&flash);
    if slot == Slot::Trial && !can_start {
        // the next run goes back to the image before it
        start::reset()
    }
    let slot = if can_start { slot } else { Slot::Missing };
    let (word, decision) = decide(word, slot);
    start::write_word(word);
    match decision {
        Decision::Start => start::order_application(),
        // the request in the boot word is carried out by the next run
        Decision::Rom => start::reset(),
    }
}

/// Carries out what the swap state asks for and verifies the slot that runs: a staged image is swapped in, one that
/// did not confirm is swapped out. `None` when the flash failed.
fn settle(flash: &RefCell<Flash>, buffer: &mut [u8]) -> Option<Slot> {
    let state = Part::new(flash, GEOMETRY.state);
    let mut aligned = [0; GEOMETRY.write as usize];
    let was_on_trial =
        SwapUpdater::new(state.clone(), &mut aligned).boot_state() == Ok(BootState::Trial);
    let config = BootConfig {
        geometry: &GEOMETRY,
        trust: Trust::Unsigned,
        product_id: PRODUCT_ID,
    };
    let outcome = boot(
        &config,
        Part::new(flash, GEOMETRY.active),
        Part::new(flash, GEOMETRY.dfu),
        state,
        Part::new(flash, GEOMETRY.floor),
        buffer,
    );
    match outcome.ok()? {
        BootOutcome::Recovery { .. } => Some(Slot::Missing),
        BootOutcome::Run { state, .. } => Some(match state {
            BootState::Trial => Slot::Trial,
            _ if was_on_trial => Slot::BroughtBack,
            _ => Slot::Settled,
        }),
    }
}

/// Whether the slot that runs holds the vectors of a program linked for it.
fn can_start(flash: &RefCell<Flash>) -> bool {
    let mut active: Partition<'_> = Part::new(flash, GEOMETRY.active);
    let mut vectors = [0; 8];
    active.read(0, &mut vectors).is_ok() && {
        let [s0, s1, s2, s3, r0, r1, r2, r3] = vectors;
        Vectors {
            stack: u32::from_le_bytes([s0, s1, s2, s3]),
            reset: u32::from_le_bytes([r0, r1, r2, r3]),
        }
        .can_start(APP_START, APP_CODE_END)
    }
}

#[exception]
unsafe fn NonMaskableInt() {
    // a flash word with an ECC error, after a power cut during a write: the read reports it
    if !ww_ecc_flash::on_nmi() {
        start::reset()
    }
}

#[exception]
unsafe fn HardFault(_frame: &ExceptionFrame) -> ! {
    start::reset()
}

#[exception]
unsafe fn DefaultHandler(_interrupt: i16) {
    start::reset()
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    start::reset()
}
