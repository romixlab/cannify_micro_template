//! The API over CAN: FDCAN1 on the TCAN1044V transceiver (TX PD1, RX PB8, standby PC13), classic frames, served by
//! a second `ww_device` server beside USB (src/ww.rs runs both). The node id and the bit rate come from the settings
//! (`device.settings.can_node_id`, `can_bit_rate`), read once here at boot. Later changes come from discovery
//! ([CanLink::take]).
//!
//! The same server takes the bus requests (Chorus, src/chorus.rs) and takes part in discovery.
//!
//! The controller, its bit timing, its filters and the framing are `cannify_micro_board::can`, which the bootloader
//! uses as well.

use cannify_micro_api::CanBitRate;
use cannify_micro_board::can::{
    self as controller, CanPins, NODE_ID_DEFAULT, Rx, Tx, assembly_len, bit_timing,
};
use cannify_micro_board::chorus::{bit_rate, can_id, kept_id};
use cannify_micro_board::settings::DeviceSettings;
use canzone::config::TimestampSource;
use cnt::cnt;
use defmt::{info, unwrap, warn};
use embassy_stm32::time::Hertz;
use embassy_stm32::timer::low_level::Timer as LowLevelTimer;
use embassy_stm32::{Peri, peripherals};
use embassy_time::Instant;
use static_cell::{ConstStaticCell, StaticCell};
use wire_weaver_can_mcan::{McanCan, RxQueue, TxFormat};
use ww_chorus::discovery::Event;
use ww_device::timed::NoTimed;
use ww_device::ww_link::can::{CLASSIC_FRAME_LEN, CanNodeId};
use ww_device::{EmbassyClock, Server};

use crate::chorus;

/// The longest message over CAN, a slot of the assembly buffer per priority class.
#[cfg(not(feature = "swap"))]
const MAX_MESSAGE_LEN: usize = 512;
/// With room for a step of an update.
#[cfg(feature = "swap")]
const MAX_MESSAGE_LEN: usize = crate::update::MESSAGE_LEN_MAX;
/// Hosts served at once over CAN, a session each.
const HOSTS: usize = 2;
/// Received frames the board keeps until its server reads them: 4 messages of 100 bytes.
#[cfg(not(feature = "swap"))]
const RX_FRAMES: usize = 64;
/// More than a step of an update, which arrives while the one before it is written.
#[cfg(feature = "swap")]
const RX_FRAMES: usize = 256;

/// The CAN server's buffers, in place in a static.
struct Buffers {
    tx_frame: [u8; CLASSIC_FRAME_LEN],
    assembly: [u8; assembly_len(MAX_MESSAGE_LEN)],
    scratch: [u8; MAX_MESSAGE_LEN],
    event_scratch: [u8; MAX_MESSAGE_LEN],
}

impl Buffers {
    const fn new() -> Self {
        Self {
            tx_frame: [0; CLASSIC_FRAME_LEN],
            assembly: [0; assembly_len(MAX_MESSAGE_LEN)],
            scratch: [0; MAX_MESSAGE_LEN],
            event_scratch: [0; MAX_MESSAGE_LEN],
        }
    }
}

/// The API served over CAN, with the board's node on the bus.
pub type CanServer =
    Server<'static, Tx, Rx, EmbassyClock, crate::ww::Medium, HOSTS, NoTimed, chorus::Bus>;

static BUFFERS: ConstStaticCell<Buffers> = ConstStaticCell::new(Buffers::new());
static CAN: StaticCell<McanCan> = StaticCell::new();
/// Received frames that wait while the server sends or runs a handler. Each takes 32 bytes of RAM.
static RX_QUEUE: ConstStaticCell<RxQueue<RX_FRAMES>> = ConstStaticCell::new(RxQueue::new());
/// The server with its session table, built in place.
static SERVER: StaticCell<CanServer> = StaticCell::new();
/// The CAN link: its server, and the controller to set up anew when the node id or the bit rate changes.
///
/// The link keeps its own node id and bit rate beside the settings: those also hold what a host stored for the next
/// boot.
pub struct CanLink {
    pub server: &'static mut CanServer,
    controller: &'static McanCan,
    /// The node id the controller takes frames for, also while the node only listens before it uses the id. `None`
    /// while the node waits for the allocator.
    own: Option<CanNodeId>,
    /// The bit rate of the bus, which a failed trial returns to.
    rate: CanBitRate,
    /// The bit rate on trial with the whole bus.
    trial: Option<CanBitRate>,
    /// What the controller is set up for.
    running: (Option<CanNodeId>, CanBitRate),
}

impl CanLink {
    /// Takes over the node id or the bit rate of `event`. The server moved the link to a new node id already.
    pub async fn take(&mut self, event: Event) {
        match event {
            Event::NodeId(kept) => self.own = kept.and_then(can_id),
            // the id stays, or the node is silent with its id kept: nothing to set up
            Event::IdConflict(_) | Event::OwnIdHeard(_) => {}
            Event::SetBitRate(rates) => {
                if let Some(rate) = bit_rate(rates) {
                    self.rate = rate;
                    self.trial = None;
                }
            }
            Event::TryBitRate(rates) => self.trial = bit_rate(rates),
            Event::ReturnBitRate => self.trial = None,
        }
        let wanted = (self.own, self.trial.unwrap_or(self.rate));
        // the end of a trial keeps the bit rate the controller is at already
        if wanted != self.running {
            self.reconfigure(wanted.0, wanted.1).await;
        }
    }

    /// Takes the controller off the bus and back with the filters of node `own` and the bit timing of `rate`. A node
    /// without a node id (`None`) takes only the frames to its groups and to every node. The frames queued in the
    /// controller go out first (the answer to the request that asked for the change), for at most the send timeout.
    async fn reconfigure(&mut self, own: Option<CanNodeId>, rate: CanBitRate) {
        let Some(timing) = bit_timing(rate) else {
            cnt!(can_bit_rate_unknown: u32);
            warn!("can: bit rate unknown, not set");
            return;
        };
        let filters = controller::filters_of(own, chorus::groups());
        let result = controller::reconfigure(self.controller, timing, &filters).await;
        match result {
            Ok(()) => {
                self.running = (own, rate);
                info!("can: node {} at {}", own.map(CanNodeId::get), timing);
            }
            Err(e) => {
                cnt!(can_reconfigure_errors: u32);
                warn!("can: set-up failed: {}", e);
            }
        }
    }
}

/// The pins and the controller of the CAN link.
pub struct CanPeripherals {
    pub pins: CanPins,
    /// Tells when a frame started on the wire ([start_frame_clock]).
    pub tim3: Peri<'static, peripherals::TIM3>,
}

/// TIM3 free-running at 1 MHz over 16 bits: the controller notes its count at the start of every frame, for the bus's
/// shared time (src/chorus.rs). It wraps every 65 ms, so frames have to be read sooner than that.
fn start_frame_clock(tim3: Peri<'static, peripherals::TIM3>) {
    let mut timer = LowLevelTimer::new(tim3);
    timer.set_tick_freq(Hertz::mhz(1));
    timer.set_max_compare_value(u16::MAX);
    timer.start();
    // dropping the timer would stop its clock
    core::mem::forget(timer);
}

/// The server's clock and TIM3 at the same moment, to put a frame's stamp on the server's clock.
fn frame_clock() -> (ww_device::Instant, u16) {
    cortex_m::interrupt::free(|_| {
        let count = embassy_stm32::pac::TIM3.cnt().read().cnt();
        let now = ww_device::Instant::from_micros(Instant::now().as_micros());
        (now, count)
    })
}

/// Starts FDCAN1 at the bit rate of the settings and builds the server for their node id. A stored node id out of
/// 1..=63 is replaced by [NODE_ID_DEFAULT], a bit rate this firmware doesn't know (stored by a newer one) by 1 Mbit/s.
pub fn init(
    p: CanPeripherals,
    settings: &DeviceSettings,
    mut link_config: ww_device::LinkConfig<'static>,
) -> CanLink {
    start_frame_clock(p.tim3);
    let node_id = settings.can_node_id;
    let kept = match CanNodeId::new(node_id) {
        Some(own) => kept_id(own, settings.can_node_id_allocated),
        None => {
            cnt!(can_node_id_invalid: u32);
            warn!(
                "can: stored node id {} out of range, {} instead",
                node_id, NODE_ID_DEFAULT
            );
            kept_id(unwrap!(CanNodeId::new(NODE_ID_DEFAULT)), false)
        }
    };
    let own = unwrap!(can_id(kept));
    let (rate, timing) = match bit_timing(settings.can_bit_rate) {
        Some(timing) => (settings.can_bit_rate, timing),
        None => {
            cnt!(can_bit_rate_unknown: u32);
            warn!("can: stored bit rate unknown, 1 Mbit/s instead");
            (CanBitRate::Mbps1, unwrap!(bit_timing(CanBitRate::Mbps1)))
        }
    };
    let can = unwrap!(controller::start(
        p.pins,
        timing,
        &controller::filters_of(Some(own), chorus::groups()),
        TimestampSource::FromTIM3,
    ));
    let can = CAN
        .init(McanCan::new(can, TxFormat::Classic, RX_QUEUE.take()).with_timestamps(frame_clock));
    controller::enable_interrupts(can);

    let buffers = BUFFERS.take();
    let seed = Instant::now().as_ticks() as u32;
    let (tx, rx) = controller::framed(
        can,
        &mut buffers.tx_frame,
        &mut buffers.assembly,
        MAX_MESSAGE_LEN,
        seed,
    );
    info!("can: node {} at {}", own.get(), timing);
    // each host's share of the queue, less a ping
    link_config.rx_frames = (RX_FRAMES / HOSTS - 1) as u8;
    let server = Server::init_with(
        SERVER.uninit(),
        link_config,
        tx,
        rx,
        EmbassyClock,
        (&mut buffers.scratch, &mut buffers.event_scratch),
        crate::ww::Medium::Can,
        NoTimed,
        chorus::init(kept, settings.can_id_policy, seed),
    );
    CanLink {
        server,
        controller: can,
        own: Some(own),
        rate,
        trial: None,
        running: (Some(own), rate),
    }
}
