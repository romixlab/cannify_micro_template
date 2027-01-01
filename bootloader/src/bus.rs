//! The board on the CAN bus: a node with discovery, and the server of `cannify_micro_boot_api`.
//!
//! The node id and the bit rate are the application's, read from its settings. The bootloader never writes them: a node
//! id given to it lasts until the next reset, and it refuses a bit rate other than the one it runs at.

use cannify_micro_api::CanBitRate;
use cannify_micro_board::can::{self, CanPins, LEVELS, SOURCES, assembly_len};
use cannify_micro_board::chorus::{Program, bits_per_second, can_id, kept_id, node_config};
use cannify_micro_board::settings::{self, BusSettings};
use cannify_micro_board::start;
use canzone::NominalBitTiming;
use canzone::config::TimestampSource;
use embassy_time::Instant;
use embedded_storage::nor_flash::NorFlash;
use portable_atomic::{AtomicU32, Ordering};
use static_cell::{ConstStaticCell, StaticCell};
use wire_weaver::ww_version::Version;
use wire_weaver_can_mcan::{McanBlockingRx, McanBlockingTx, McanCan, RxQueue, TxFormat};
use ww_chorus::discovery::{Event, IdPolicy, KeptId, MovableNode, NodeDiscovery};
use ww_chorus::ww_chorus_api::{BusBitRates, IdOrigin, Mode};
use ww_device::DisconnectReason;
use ww_device::blocking::Server;
use ww_device::can::{CanSink, CanSource};
use ww_device::chorus::DiscoveryOnly;
use ww_device::timed::NoTimed;
use ww_device::ww_link::can::{AnonymousId, CLASSIC_FRAME_LEN, CanNodeId};

use crate::api::{self, Backend};

/// The longest message: a WRITE of `ww_dfu::MAX_PIECE_LEN` bytes, its path and its other arguments.
const MESSAGE_LEN_MAX: usize = 1152;
/// Received frames that wait while the program erases, writes or checks the slot. Each takes 32 bytes of RAM.
const RX_FRAMES: usize = 256;
/// The bit rate of a board without readable settings.
const RATE_DEFAULT: CanBitRate = CanBitRate::Mbps1;

/// It serves one host at a time: one installs firmware.
type CanServer = Server<
    'static,
    CanSink<McanBlockingTx<'static>>,
    (),
    NoTimed,
    DiscoveryOnly<'static, 'static, MovableNode>,
    CanSource<(), SOURCES, LEVELS>,
    LEVELS,
>;

struct Buffers {
    tx_frame: [u8; CLASSIC_FRAME_LEN],
    assembly: [u8; assembly_len(MESSAGE_LEN_MAX)],
    scratch: [u8; MESSAGE_LEN_MAX],
    event_scratch: [u8; MESSAGE_LEN_MAX],
}

static BUFFERS: ConstStaticCell<Buffers> = ConstStaticCell::new(Buffers {
    tx_frame: [0; CLASSIC_FRAME_LEN],
    assembly: [0; assembly_len(MESSAGE_LEN_MAX)],
    scratch: [0; MESSAGE_LEN_MAX],
    event_scratch: [0; MESSAGE_LEN_MAX],
});
static RX_QUEUE: ConstStaticCell<RxQueue<RX_FRAMES, CLASSIC_FRAME_LEN, 0, 0>> =
    ConstStaticCell::new(RxQueue::new());
static CAN: StaticCell<McanCan> = StaticCell::new();
static SERVER: StaticCell<CanServer> = StaticCell::new();
static DISCOVERY: StaticCell<NodeDiscovery<'static, MovableNode>> = StaticCell::new();
/// The bit rate of the bus in bits per second, for [`runs_at`], which is a plain function.
static BITS_PER_SECOND: AtomicU32 = AtomicU32::new(0);

/// What the application's settings say about the bus.
#[derive(Clone, Copy)]
pub(crate) struct Address {
    /// `None`: ask the bus's allocator.
    node: Option<KeptId>,
    rate: CanBitRate,
}

impl Address {
    /// Reads the settings in `flash`, and gives the flash back. Nothing is written.
    pub(crate) fn read<F: NorFlash>(flash: F) -> (Self, F) {
        let (settings, flash) = settings::read(flash);
        let address = settings.map_or(
            Self {
                node: None,
                rate: RATE_DEFAULT,
            },
            Self::of,
        );
        (address, flash)
    }

    fn of(settings: BusSettings) -> Self {
        Self {
            // handed over as an id of the allocator, whoever gave it: a host that sets an id is a change then, even
            // when it is the same id ([`CanBus::follow`])
            node: CanNodeId::new(settings.can_node_id).map(|own| kept_id(own, true)),
            rate: match settings.can_bit_rate {
                // of a newer application: this program has no timing for it
                CanBitRate::Newer(_) => RATE_DEFAULT,
                rate => rate,
            },
        }
    }
}

/// The CAN link with its server and its node.
pub(crate) struct CanBus {
    server: &'static mut CanServer,
    frames: McanBlockingRx<'static>,
    controller: &'static McanCan,
    timing: NominalBitTiming,
}

impl CanBus {
    /// Goes on the bus at `address`. Received frames wait in the queue until [`Self::serve`].
    pub(crate) fn start(pins: CanPins, address: Address) -> Self {
        let timing = can::bit_timing(address.rate).expect("`Address` holds known rates only");
        let rate = bits_per_second(address.rate).expect("`Address` holds known rates only");
        BITS_PER_SECOND.store(rate, Ordering::Relaxed);
        let filters = can::filters_of(address.node.and_then(can_id), []);
        let Ok(controller) = can::start(pins, timing, &filters, TimestampSource::None) else {
            // the controller did not start: try again from a reset, off the bus nobody reaches this program
            start::reset()
        };
        let controller: &'static McanCan =
            CAN.init(McanCan::new(controller, TxFormat::Classic, RX_QUEUE.take()));
        can::enable_interrupts(controller);

        let buffers = BUFFERS.take();
        let seed = Instant::now().as_ticks() as u32;
        let (tx, frames) = controller.split_blocking();
        let mut link = api::link_config();
        // the queue, less a ping
        link.rx_frames = (RX_FRAMES - 1) as u8;
        let mut server = Server::on_bus::<_, LEVELS>(
            link,
            CanSink::anonymous(tx, AnonymousId::from_bits(seed)),
            // the node's discovery gives both halves the node id
            CanSource::unaddressed(()).with_groups(),
            &mut buffers.tx_frame,
            &mut buffers.assembly,
            &mut buffers.scratch,
            &mut buffers.event_scratch,
        )
        .with_discovery_only(discovery(address.node, seed));
        server.on_transport_up(now());
        let server = SERVER.init(server);
        Self {
            server,
            frames,
            controller,
            timing,
        }
    }

    /// Handles one received frame with `backend`, or without one what is due by now. Tells whether a host called this
    /// board. Call it in a loop.
    pub(crate) fn serve(&mut self, backend: &mut Backend) -> bool {
        let now = now();
        if !self.server.is_transport_up() {
            // a frame did not go out: nobody else was on the bus
            self.server.on_transport_up(now);
        }
        let mut data = [0; CLASSIC_FRAME_LEN];
        // what these return about the session is in `is_up` as well
        if let Ok(Some(frame)) = self.frames.try_receive(&mut data) {
            let _ = self.server.on_can_frame(now, frame, &data, backend);
        } else {
            // only now: the frames of a host that waited while the flash was written are its signs of life
            let _ = self.server.poll(now);
            let _ = self.server.poll_timed(now, backend);
        }
        let is_named = self.follow();
        is_named || self.server.is_up()
    }

    /// Takes over a node id from discovery. Tells whether a host set one for this board by its unique id.
    fn follow(&mut self) -> bool {
        let mut is_named = false;
        while let Some(event) = self.server.bus_mut().take_event() {
            let Event::NodeId(kept) = event else {
                // a movable id has no conflict, and `runs_at` refuses every change of the bit rate
                continue;
            };
            // the allocator answers a board without an id: that is no call
            is_named |= kept.is_some_and(|kept| kept.origin == IdOrigin::Set);
            // discovery says `Operational` once it has a node id
            self.server.bus_mut().discovery().set_mode(Mode::Update);
            let filters = can::filters_of(kept.and_then(can_id), []);
            let reconfigured = can::reconfigure_blocking(self.controller, self.timing, &filters);
            if reconfigured.is_err() {
                // off the bus nobody reaches this program, and a reset sets the controller up from the start
                start::reset();
            }
        }
        is_named
    }

    /// Ends the sessions, and sends what is still queued.
    pub(crate) fn stop(&mut self) {
        self.server
            .disconnect(now(), DisconnectReason::RequestByUser);
    }
}

/// The time now, as the server takes it.
fn now() -> ww_device::Instant {
    ww_device::Instant::from_micros(Instant::now().as_micros())
}

/// The discovery of the node.
fn discovery(kept: Option<KeptId>, seed: u32) -> &'static mut NodeDiscovery<'static, MovableNode> {
    let config = node_config(Program {
        api_hash: api::api_hash(),
        firmware: VERSION,
        groups: &[],
        // the id is used at once, without listening for another board first: the start of the application waits
        id_policy: IdPolicy::Movable,
        can_run_at: runs_at,
    });
    let discovery = DISCOVERY.init(NodeDiscovery::movable(config, kept, None, seed));
    discovery.set_mode(Mode::Update);
    discovery
}

/// Whether the bus runs at `rates` already: this program takes no other.
fn runs_at(rates: BusBitRates) -> bool {
    rates.data.is_none() && rates.nominal.get() == BITS_PER_SECOND.load(Ordering::Relaxed)
}

/// This program's version, from its Cargo.toml.
const VERSION: Version<'static> = Version::new(
    number(env!("CARGO_PKG_VERSION_MAJOR")),
    number(env!("CARGO_PKG_VERSION_MINOR")),
    number(env!("CARGO_PKG_VERSION_PATCH")),
);

const fn number(text: &str) -> u32 {
    match u32::from_str_radix(text, 10) {
        Ok(number) => number,
        Err(_) => panic!("cargo sets the version's numbers"),
    }
}
