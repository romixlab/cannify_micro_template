//! The board on the CAN bus: a node with discovery, and the server of `cannify_micro_boot_api`.
//!
//! The node id and the bit rate are the application's, read from its settings. The bootloader never writes them: a node
//! id given to it lasts until the next reset, and it refuses a bit rate other than the one it runs at.

use cannify_micro_api::CanBitRate;
use cannify_micro_board::can::{self, CanPins, Rx, Tx, assembly_len};
use cannify_micro_board::chorus::{Program, bits_per_second, can_id, kept_id, node_config};
use cannify_micro_board::settings::{self, DeviceSettings};
use canzone::NominalBitTiming;
use canzone::config::TimestampSource;
use embassy_time::Instant;
use embedded_storage::nor_flash::NorFlash;
use portable_atomic::{AtomicU32, Ordering};
use static_cell::{ConstStaticCell, StaticCell};
use wire_weaver::ww_version::Version;
use wire_weaver::{CallContext, EventQueue, NoopRawMutex, WireWeaverAsyncApiBackend};
use wire_weaver_can_mcan::{McanCan, RxQueue, TxFormat};
use ww_chorus::discovery::{Event, IdPolicy, KeptId, NodeDiscovery};
use ww_chorus::ww_chorus_api::{BusBitRates, IdOrigin, Mode};
use ww_chorus::{Node, Table};
use ww_client_server::held::SharedTime;
use ww_device::chorus::{Chorus, Discovering};
use ww_device::timed::NoTimed;
use ww_device::ww_link::can::{CLASSIC_FRAME_LEN, CanNodeId};
use ww_device::{DisconnectReason, EmbassyClock, Ready, Server};

use crate::api;

/// The longest message: a WRITE of `ww_dfu::MAX_PIECE_LEN` bytes, its path and its other arguments.
const MESSAGE_LEN_MAX: usize = 1152;
/// Hosts served at once: one installs firmware.
const HOSTS: usize = 1;
/// Received frames that wait while the program erases, writes or checks the slot. Each takes 32 bytes of RAM.
const RX_FRAMES: usize = 256;
/// The bit rate of a board without readable settings.
const RATE_DEFAULT: CanBitRate = CanBitRate::Mbps1;

/// Groups, sync points, request bytes and waiting requests of the node: it serves no role and is in no group.
const GROUPS: usize = 1;
const SYNCS: usize = 1;
const REQUEST_LEN: usize = 16;
const AT: usize = 0;

type BusNode = Node<GROUPS, SYNCS, REQUEST_LEN, AT>;
type Bus = Chorus<
    'static,
    fn() -> SharedTime,
    GROUPS,
    SYNCS,
    REQUEST_LEN,
    AT,
    Discovering<'static, 'static>,
>;
type CanServer = Server<'static, Tx, Rx, EmbassyClock, (), HOSTS, NoTimed, Bus>;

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
static RX_QUEUE: ConstStaticCell<RxQueue<RX_FRAMES>> = ConstStaticCell::new(RxQueue::new());
static CAN: StaticCell<McanCan> = StaticCell::new();
static SERVER: StaticCell<CanServer> = StaticCell::new();
static DISCOVERY: StaticCell<NodeDiscovery<'static>> = StaticCell::new();
/// No role, no group, no sync point: hosts reach this program by its node id and by discovery only.
static TABLE: Table = Table {
    roles: &[],
    groups: &[],
    sync_points: &[],
};
static NODE: ConstStaticCell<BusNode> = ConstStaticCell::new(Node::new(&TABLE));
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
    pub(crate) async fn read<F: NorFlash>(flash: F) -> (Self, F) {
        let mut store = settings::store(flash);
        let mut settings = settings::defaults();
        let report = settings.load(&mut store).await;
        let is_readable =
            matches!(report, Ok(report) if report.found && report.unreadable.is_none());
        let address = if is_readable {
            Self::of(settings.get())
        } else {
            Self {
                node: None,
                rate: RATE_DEFAULT,
            }
        };
        (address, store.into_flash().into_inner())
    }

    fn of(settings: &DeviceSettings) -> Self {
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
    controller: &'static McanCan,
    timing: NominalBitTiming,
}

impl CanBus {
    /// Goes on the bus at `address`. Received frames wait in the queue until [`Self::serve_until`].
    pub(crate) fn start(pins: CanPins, address: Address) -> Self {
        let timing = can::bit_timing(address.rate).expect("`Address` holds known rates only");
        let rate = bits_per_second(address.rate).expect("`Address` holds known rates only");
        BITS_PER_SECOND.store(rate, Ordering::Relaxed);
        let filters = can::filters_of(address.node.and_then(can_id), []);
        let Ok(controller) = can::start(pins, timing, &filters, TimestampSource::None) else {
            // the controller did not start: try again from a reset, off the bus nobody reaches this program
            crate::start::reset()
        };
        let controller: &'static McanCan =
            CAN.init(McanCan::new(controller, TxFormat::Classic, RX_QUEUE.take()));
        can::enable_interrupts(controller);

        let buffers = BUFFERS.take();
        let seed = Instant::now().as_ticks() as u32;
        let (tx, rx) = can::framed(
            controller,
            &mut buffers.tx_frame,
            &mut buffers.assembly,
            MESSAGE_LEN_MAX,
            seed,
        );
        let mut link = api::link_config();
        // the queue, less a ping
        link.rx_frames = (RX_FRAMES / HOSTS - 1) as u8;
        let server = Server::init_with(
            SERVER.uninit(),
            link,
            tx,
            rx,
            EmbassyClock,
            (&mut buffers.scratch, &mut buffers.event_scratch),
            (),
            NoTimed,
            node(address.node, seed),
        );
        Self {
            server,
            controller,
            timing,
        }
    }

    /// Waits for a message or for `at`, whichever comes first, and handles it with `backend`. Tells whether a host
    /// called this board.
    pub(crate) async fn serve_until<B>(&mut self, at: Instant, backend: &mut B) -> bool
    where
        B: WireWeaverAsyncApiBackend<Medium = ()>,
    {
        let at = ww_device::Instant::from_micros(at.as_micros());
        let ready: Ready = self.server.wait_until(Some(at)).await;
        if !ready.is_due() {
            // what it says about sessions is in `is_up` as well
            let _ = self.server.handle(ready, backend).await;
        }
        let is_named = self.follow().await;
        is_named || self.server.is_up()
    }

    /// Takes over a node id from discovery. Tells whether a host set one for this board by its unique id.
    async fn follow(&mut self) -> bool {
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
            let reconfigured = can::reconfigure(self.controller, self.timing, &filters).await;
            if reconfigured.is_err() {
                // off the bus nobody reaches this program, and a reset sets the controller up from the start
                crate::start::reset();
            }
        }
        is_named
    }

    /// Ends the sessions, and sends what is still queued.
    pub(crate) async fn stop(&mut self) {
        self.server
            .disconnect(DisconnectReason::RequestByUser)
            .await;
    }
}

/// The node with its discovery.
fn node(kept: Option<KeptId>, seed: u32) -> Bus {
    let config = node_config(Program {
        api_hash: api::api_hash(),
        firmware: VERSION,
        groups: &[],
        // the id is used at once, without listening for another board first: the start of the application waits
        id_policy: IdPolicy::Movable,
        can_run_at: runs_at,
    });
    let discovery = DISCOVERY.init(NodeDiscovery::new(config, kept, None, seed));
    discovery.set_mode(Mode::Update);
    Chorus::new(NODE.take(), (|| SharedTime::Free) as fn() -> SharedTime).with_discovery(discovery)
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

/// Answers nothing: the backend of the short time the bootloader listens in. A session that opens ends that time, so
/// its requests meet [`crate::api::Update`].
pub(crate) struct Listener;

impl WireWeaverAsyncApiBackend for Listener {
    type Medium = ();
    type Lock = NoopRawMutex;

    async fn process_bytes<'a>(
        &mut self,
        _origin: &CallContext,
        _out: &mut EventQueue<'_, Self::Lock>,
        _medium: (),
        _data: &[u8],
        _scratch: &'a mut [u8],
    ) -> Result<&'a [u8], wire_weaver::shrink_wrap::Error> {
        Ok(&[])
    }

    fn version(&self) -> wire_weaver::prelude::FullVersion<'_> {
        cannify_micro_boot_api::CANNIFY_MICRO_BOOT_FULL_GID
    }
}
