//! The CAN bootloader of the B129A (STM32G0B1CE). README.md explains it to a user.
//!
//! One run goes like this: [`start::run_ordered_application`] starts the application when the run before verified it.
//! Otherwise the program goes on the bus, verifies the application's slot and decides with
//! `cannify_micro_boot::decide`: it leaves for the application, or it stays and serves updates.
#![no_std]
#![no_main]

mod api;
mod bus;
mod flash;
mod layout;
mod start;
mod watchdog;

use core::cell::RefCell;
use core::panic::PanicInfo;

use cannify_micro_board::can::CanPins;
use cannify_micro_board::clock;
use cannify_micro_boot::{
    BootWord, Call, Decision, Image, PRODUCT, PRODUCT_ID, Reboot, Vectors, decide, word_after,
    word_released,
};
use chunky::descriptor::Trust;
use chunky::in_place::{BootConfig, BootOutcome, InPlaceUpdater, boot};
use chunky::{Part, ReadOnly};
use chunky_ww::{ChunkyNode, Limits, NodeConfig, buf_len};
use cortex_m_rt::{ExceptionFrame, entry, exception};
use embassy_executor::{Executor, Spawner};
use embassy_time::{Duration, Instant, Timer};
use embedded_storage::nor_flash::ReadNorFlash;
use static_cell::{ConstStaticCell, StaticCell};
use ww_ecc_flash::EccSafeFlash;

use api::{Flash, Leave, Partition, Update};
use bus::{Address, CanBus, Listener};
use flash::{ChipFlash, Watched};
use layout::{APP_CODE_END, APP_START, FLASH_START, GEOMETRY};

/// How long the bootloader listens for a call before it starts a verified application.
const LISTEN: Duration = Duration::from_millis(300);
/// From an installed image to its start, unless the host reboots the board earlier.
const INSTALLED: Duration = Duration::from_secs(1);
/// From the last message to the reset: the frames in the controller go out, at 125 kbit/s too.
const LAST_FRAMES: Duration = Duration::from_millis(20);
/// The watchdog is fed at least this often.
const FEED_PERIOD: Duration = Duration::from_secs(1);

static EXECUTOR: StaticCell<Executor> = StaticCell::new();
static FLASH: StaticCell<RefCell<Flash>> = StaticCell::new();
/// Scratch of the checks and of the update node.
static NODE_BUFFER: ConstStaticCell<[u8; buf_len(&GEOMETRY)]> =
    ConstStaticCell::new([0; buf_len(&GEOMETRY)]);

#[entry]
fn main() -> ! {
    // first: returns only when the last run did not order the application
    start::run_ordered_application();
    watchdog::start();
    EXECUTOR.init(Executor::new()).run(|spawner: Spawner| {
        let Ok(task) = run() else {
            // unreachable: the task is spawned once
            start::reset()
        };
        spawner.spawn(task);
    })
}

#[embassy_executor::task]
async fn run() {
    // before embassy's init, which can clear the backup registers
    let word = start::read_word();
    let p = embassy_stm32::init(clock::config());
    clock::enable_prefetch();
    // the request is taken: a reset from here on starts the application, unless something else is against it
    start::write_word(word.take_request());

    let (address, flash) = Address::read(ChipFlash::new(p.FLASH)).await;
    // SAFETY: the offsets of `ChipFlash` start at FLASH_START, where the flash is mapped
    let flash = unsafe { EccSafeFlash::new_strict(flash, FLASH_START) };
    let flash: &'static RefCell<Flash> = FLASH.init(RefCell::new(Watched(flash)));
    let pins = CanPins {
        tx: p.PD1,
        rx: p.PB8,
        standby: p.PC13,
    };
    // on the bus before the slot is verified: calls from then on wait in the receive queue
    let mut bus = CanBus::start(pins, address);

    let buffer = NODE_BUFFER.take();
    let mut active = Part::new(flash, GEOMETRY.active);
    let found = verify(&mut active, buffer);
    let image = if found.is_verified && found.can_start {
        Image::Verified
    } else {
        Image::Missing
    };
    let mut decision = decide(word, image, Call::NotHeard);
    if decision == Decision::Start {
        decision = decide(word, image, listen(&mut bus).await);
    }
    let word = word_after(word, decision);
    start::write_word(word);
    match decision {
        Decision::Start => {
            bus.stop().await;
            Timer::after(LAST_FRAMES).await;
            start::order_application()
        }
        Decision::Stay(_) => serve(bus, flash, found.is_verified, buffer, word).await,
    }
}

/// What is in the slot.
struct Found {
    /// The hashes are right, and the image is for this board.
    is_verified: bool,
    /// Its vectors are those of a program linked for the slot.
    can_start: bool,
}

/// Verifies the whole slot. A slot that cannot be read holds no image: the board stays reachable then.
fn verify(active: &mut Partition<Flash>, buffer: &mut [u8]) -> Found {
    let config = BootConfig {
        geometry: &GEOMETRY,
        trust: Trust::Unsigned,
        product_id: PRODUCT_ID,
    };
    // the preset has no FLOOR: an empty partition
    let mut floor = active.prefix(0);
    let outcome = boot(&config, active, &mut floor, buffer);
    let mut vectors = [0; 8];
    let can_start = active.read(0, &mut vectors).is_ok() && {
        let [s0, s1, s2, s3, r0, r1, r2, r3] = vectors;
        Vectors {
            stack: u32::from_le_bytes([s0, s1, s2, s3]),
            reset: u32::from_le_bytes([r0, r1, r2, r3]),
        }
        .can_start(APP_START, APP_CODE_END)
    };
    Found {
        is_verified: matches!(outcome, Ok(BootOutcome::Run { .. })),
        can_start,
    }
}

/// Listens for [`LISTEN`]: a host calls by opening a session, or by setting this board's node id by its unique id.
async fn listen(bus: &mut CanBus) -> Call {
    let end = Instant::now() + LISTEN;
    watchdog::feed();
    while Instant::now() < end {
        if bus.serve_until(end, &mut Listener).await {
            return Call::Heard;
        }
    }
    Call::NotHeard
}

/// Serves updates until a host sends the board on.
async fn serve(
    mut bus: CanBus,
    flash: &'static RefCell<Flash>,
    is_verified: bool,
    buffer: &'static mut [u8],
    word: BootWord,
) -> ! {
    let slot = Part::new(flash, GEOMETRY.active);
    let config = NodeConfig {
        geometry: &GEOMETRY,
        trust: Trust::Unsigned,
        product_id: PRODUCT_ID,
        product: PRODUCT,
        floor: 0,
        limits: Limits {
            max_piece: u32::from(ww_dfu::MAX_PIECE_LEN.get()),
            // an erase in the bank this code runs from stops it
            in_flight: 1,
            writes_in_background: false,
        },
    };
    let node = ChunkyNode::new(
        config,
        ReadOnly::new(slot.clone()),
        slot.prefix(GEOMETRY.image_len()),
        InPlaceUpdater::new(Part::new(flash, GEOMETRY.state), is_verified),
        buffer,
    );
    let Ok(node) = node else {
        // the slot does not verify any more, or the flash failed: look at it again from the start
        start::reset()
    };
    let mut update = Update::new(node);
    let mut leave: Option<(Leave, Instant)> = None;
    loop {
        watchdog::feed();
        let now = Instant::now();
        let at = leave.map_or(now + FEED_PERIOD, |(_, at)| at.min(now + FEED_PERIOD));
        bus.serve_until(at, &mut update).await;
        if let Some(asked) = update.take_leave() {
            let wait = match asked {
                Leave::Installed => INSTALLED,
                Leave::Application | Leave::Updater => Duration::from_ticks(0),
            };
            leave = Some((asked, Instant::now() + wait));
        }
        if let Some((into, at)) = leave
            && Instant::now() >= at
        {
            bus.stop().await;
            Timer::after(LAST_FRAMES).await;
            start::write_word(match into {
                // the next run verifies the slot, listens and starts it
                Leave::Installed | Leave::Application => word_released(word),
                Leave::Updater => word.reboot(Reboot::Rom),
            });
            start::reset()
        }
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
