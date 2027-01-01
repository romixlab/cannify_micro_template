//! The update this firmware receives while it runs (cargo feature `swap`): chunky's node on the two slots, served over
//! USB and CAN by src/ww/dfu.rs.
//!
//! The new image is written to the second slot, `mark_staged` arms it, and the swap bootloader (`swap_bootloader/`)
//! exchanges the slots after the next reset. The new image then runs on trial: [Update::confirm_once] keeps it once
//! src/health.rs says that it is healthy, and a reset before that brings the old one back.
//!
//! The second slot is in flash bank 2 and this code in bank 1, so the CPU and the CAN interrupt go on while a page is
//! erased or written. Only the swap state is in bank 1: staging and confirming stop the CPU for an erase.

use core::cell::RefCell;
use core::ops::Range;

use cannify_micro_board::flash::{ChipFlash, FLASH_START, Shared, Watched, Writable};
use cannify_micro_board::settings;
use cannify_micro_boot::swap::GEOMETRY;
use cannify_micro_boot::{PRODUCT, PRODUCT_ID};
use chunky::descriptor::Trust;
use chunky::floor::read_floor;
use chunky::{Part, ReadOnly};
use chunky_swap::SwapUpdater;
use chunky_ww::{ChunkyNode, Limits, NodeConfig, buf_len};
use cnt::cnt;
use defmt::{info, unwrap, warn};
use embassy_stm32::{Peri, peripherals};
use embassy_time::Instant;
use static_cell::{ConstStaticCell, StaticCell};
use ww_dfu::{ChunkState, Error, MAX_CHUNKS_PAGE};
use ww_ecc_flash::{EccSafeFlash, EccStrictFlash};
use ww_stream::sink::SinkCredit;

/// The longest message of both links: a WRITE of `ww_dfu::MAX_PIECE_LEN` bytes, its path and its other arguments.
pub const MESSAGE_LEN_MAX: usize = 1152;

/// What this program may erase and write: the swap state, the slot it does not run from, and the settings. The version
/// floor and the slot it runs from are the bootloader's.
pub struct StateSlotAndSettings;

impl Writable for StateSlotAndSettings {
    const RANGES: &'static [Range<u32>] = &[
        GEOMETRY.state.offset..GEOMETRY.state.offset + GEOMETRY.state.len,
        GEOMETRY.dfu.offset..GEOMETRY.dfu.offset + GEOMETRY.dfu.len,
        settings::FLASH_RANGE,
    ];
}

/// The chip's flash, as the settings get it too: they have a wrapper of their own for words with ECC errors.
pub type SharedFlash = Shared<ChipFlash<StateSlotAndSettings>>;
/// The flash of the slots: a word with an ECC error is an error here, and every access feeds the watchdog.
type SlotFlash = Watched<EccStrictFlash<SharedFlash>>;
type Partition = Part<'static, SlotFlash>;
/// chunky's node: it only reads the slot that runs.
type Node = ChunkyNode<'static, ReadOnly<Partition>, Partition, SwapUpdater<'static, Partition>>;

static CHIP: StaticCell<RefCell<ChipFlash<StateSlotAndSettings>>> = StaticCell::new();
static SLOTS: StaticCell<RefCell<SlotFlash>> = StaticCell::new();
/// Scratch of the node: a chunk, and the head of a step.
static BUFFER: ConstStaticCell<[u8; buf_len(&GEOMETRY)]> =
    ConstStaticCell::new([0; buf_len(&GEOMETRY)]);
/// A write unit for the swap state.
static ALIGNED: ConstStaticCell<[u8; GEOMETRY.write as usize]> =
    ConstStaticCell::new([0; GEOMETRY.write as usize]);

/// The state of `device.boot` and `device.dfu`.
pub struct Update {
    pub node: Node,
    /// One page of `Inventory::chunks`
    pub page: [ChunkState; MAX_CHUNKS_PAGE],
    /// Receive buffer of the `plan` sink
    pub plan_credit: SinkCredit,
    /// Nothing is left to confirm in this boot
    settled: bool,
}

/// Takes the flash: one handle for the settings, and the update node on the slots. It hashes the slot that runs, which
/// stops everything else meanwhile.
///
/// # Panics
///
/// When the flash does not read, or the slot does not verify: the bootloader verified it just before, so a reset is
/// the way on. An image on trial goes back then.
pub fn start(peripheral: Peri<'static, peripherals::FLASH>) -> (SharedFlash, Update) {
    let chip = Shared::new(CHIP.init(RefCell::new(ChipFlash::new(peripheral))));
    // SAFETY: the offsets of `ChipFlash` start at FLASH_START, where the flash is mapped
    let slots = unsafe { EccSafeFlash::new_strict(chip.clone(), FLASH_START) };
    let slots: &'static RefCell<SlotFlash> = SLOTS.init(RefCell::new(Watched(slots)));
    let buffer = BUFFER.take();
    let started = Instant::now();
    let Ok(floor) = read_floor(
        &mut Part::new(slots, GEOMETRY.floor),
        GEOMETRY.write as usize,
        buffer,
    ) else {
        defmt::panic!("update: the version floor does not read");
    };
    let config = NodeConfig {
        geometry: &GEOMETRY,
        trust: Trust::Unsigned,
        product_id: PRODUCT_ID,
        product: PRODUCT,
        floor,
        limits: Limits {
            max_piece: u32::from(ww_dfu::MAX_PIECE_LEN.get()),
            // the handlers wait for the flash
            in_flight: 1,
            writes_in_background: false,
        },
    };
    let node = ChunkyNode::new(
        config,
        ReadOnly::new(Part::new(slots, GEOMETRY.active)),
        // as long as the slot that runs, descriptor included: the last page is the swap's
        Part::new(slots, GEOMETRY.dfu).prefix(GEOMETRY.active.len),
        SwapUpdater::new(Part::new(slots, GEOMETRY.state), ALIGNED.take()),
        buffer,
    );
    let Ok(mut node) = node else {
        defmt::panic!("update: the slot that runs does not verify");
    };
    info!(
        "update: {} after {} ms",
        node.boot_state(),
        started.elapsed().as_millis()
    );
    let item_max = crate::ww::plan_item_len_max();
    let update = Update {
        node,
        page: [ChunkState::Blank; MAX_CHUNKS_PAGE],
        // room for two of the largest segments
        plan_credit: SinkCredit::sized_for(2 * unwrap!(item_max), item_max),
        settled: false,
    };
    (chip, update)
}

impl Update {
    /// Call it once this start is healthy: keeps an image on trial. Does nothing from the second call on.
    pub fn confirm_once(&mut self) {
        if self.settled {
            return;
        }
        match self.node.confirm() {
            Ok(()) => {
                self.settled = true;
                info!("update: the running image is confirmed");
            }
            Err(Error::WrongState(_)) => {
                self.settled = true;
                warn!("update: a host refused this image, the next reset brings the old one back");
            }
            Err(e) => {
                // tried again at the next turn
                cnt!(update_confirm_errors: u32);
                warn!("update: not confirmed: {}", e);
            }
        }
    }
}
