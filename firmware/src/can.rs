//! The API over CAN: FDCAN1 on the TCAN1044V transceiver (TX PD1, RX PB8, standby PC13), classic frames, served by
//! a second `ww_device` server beside USB (src/ww.rs runs both). The node id and the bit rate come from the settings
//! (`device.settings.can_node_id`, `can_bit_rate`), read once here at boot. Later changes come from discovery
//! ([CanLink::take]).
//!
//! The same server takes the bus requests (Chorus, src/chorus.rs) and takes part in discovery.
//!
//! WireWeaver frames have 29-bit identifiers: the controller keeps only extended data frames to this node, to a group
//! or to every node (`wire_weaver_can_mcan::set_filters`), and rejects the rest. The board has no bus terminator.

use cannify_micro_api::{CanBitRate, CanIdPolicy};
use canzone::config::{DataBitTiming, FrameTransmissionConfig, GlobalFilter, NonMatchingFilter, TimestampSource, TransceiverDelayCompensation};
use canzone::{FdCanInstance, FdCanInstances, InterruptLine, NominalBitTiming};
use cnt::cnt;
use defmt::{info, unwrap, warn};
use embassy_stm32::gpio::{Level, Output, Speed};
use embassy_stm32::time::Hertz;
use embassy_stm32::timer::low_level::Timer as LowLevelTimer;
use embassy_stm32::{Peri, interrupt, peripherals};
use embassy_time::Instant;
use static_cell::{ConstStaticCell, StaticCell};
use wire_weaver_can_mcan::{McanCan, RxQueue, TxFormat, set_filters};
use ww_chorus::discovery::Event;
use ww_device::can::{CanSink, CanSource};
use ww_device::client::Peers;
use ww_device::timed::NoTimed;
use ww_device::transport::{MessageTx, RxFramer};
use ww_device::ww_link::can::{AnonymousId, CanFilter, CanForm, CanNodeId, CanSender};
use ww_device::{EmbassyClock, FramedRx, FramedTx, Server};
use ww_tap::NoTap;

use crate::chorus;
use crate::settings::DeviceSettings;

/// The node id of a board whose settings have none.
pub const NODE_ID_DEFAULT: u8 = 16;
/// The longest message over CAN, a slot of the assembly buffer per priority class.
const MAX_MESSAGE_LEN: usize = 512;
/// Priority classes kept apart (`CanSource`'s `LEVELS`).
const LEVELS: usize = 3;
/// Node ids with a count table entry: every id, so that any host may connect (a host is node 63 by default).
const SOURCES: usize = 64;
/// Hosts served at once over CAN, a session each.
const HOSTS: usize = 2;
/// Received frames the board keeps until its server reads them: 4 messages of 100 bytes, which take more classic
/// frames.
pub const RX_FRAMES: usize =
    if cfg!(any(feature = "bus2-classic", feature = "both-classic")) { 128 } else { 64 };

/// The frames of the link.
#[cfg(not(any(feature = "bus2-classic", feature = "both-classic")))]
type Framing = ww_device::ww_link::CanFdFraming;
#[cfg(any(feature = "bus2-classic", feature = "both-classic"))]
type Framing = ww_device::ww_link::CanFraming;
/// The longest frame.
const FRAME_LEN: usize = <Framing as CanForm>::FRAME_LEN;

/// The data phase of CAN FD frames, in time quanta of the 40 MHz kernel clock.
#[derive(Copy, Clone)]
pub struct DataPhase {
    pub seg1: u8,
    pub seg2: u8,
    /// The second sample point after the measured loop delay: where the sample point is.
    pub tdc_offset: u8,
}

/// The controllers of the link: one, or two with the same frames on both ([crate::both]).
#[cfg(not(feature = "peer-both"))]
const BUSES: usize = 1;
/// The data phase of each, `None` for classic frames. 5 Mbit/s: 8 tq, sampled at 75 %.
#[cfg(not(any(feature = "peer-bus2", feature = "peer-both")))]
const DATA_PHASES: [Option<DataPhase>; BUSES] = [Some(DataPhase { seg1: 5, seg2: 2, tdc_offset: 6 })];
#[cfg(not(any(feature = "peer-bus2", feature = "peer-both")))]
const INSTANCES: [FdCanInstance; BUSES] = [FdCanInstance::FdCan1];
#[cfg(feature = "peer-bus2")]
const DATA_PHASES: [Option<DataPhase>; BUSES] = [crate::bus2::DATA_PHASE];
#[cfg(feature = "peer-bus2")]
const INSTANCES: [FdCanInstance; BUSES] = [crate::bus2::INSTANCE];
#[cfg(feature = "peer-both")]
use crate::both::{BUSES, DATA_PHASES, INSTANCES};

/// The halves of the driver.
#[cfg(not(feature = "peer-both"))]
type TxDriver = wire_weaver_can_mcan::McanTx<'static>;
#[cfg(not(feature = "peer-both"))]
type RxDriver = wire_weaver_can_mcan::McanRx<'static>;
#[cfg(feature = "peer-both")]
use can_peer_test::both::{Rx as RxDriver, Tx as TxDriver};

/// The CAN server's buffers, in place in a static.
struct Buffers {
    tx_frame: [u8; FRAME_LEN],
    assembly: [u8; LEVELS * MAX_MESSAGE_LEN + FRAME_LEN],
    scratch: [u8; MAX_MESSAGE_LEN],
    event_scratch: [u8; MAX_MESSAGE_LEN],
}

impl Buffers {
    const fn new() -> Self {
        Self {
            tx_frame: [0; FRAME_LEN],
            assembly: [0; LEVELS * MAX_MESSAGE_LEN + FRAME_LEN],
            scratch: [0; MAX_MESSAGE_LEN],
            event_scratch: [0; MAX_MESSAGE_LEN],
        }
    }
}

/// The API served over CAN, with the board's node on the bus.
type Tx = FramedTx<'static, CanSink<TxDriver, Framing>>;
pub type CanServer = Server<
    'static,
    Tx,
    FramedRx<
        'static,
        CanSource<RxDriver, SOURCES, LEVELS, Framing>,
        NoTap,
        RxFramer<'static, Framing, CanSender, LEVELS>,
    >,
    EmbassyClock,
    crate::ww::Medium,
    HOSTS,
    NoTimed,
    chorus::Bus,
    Peers<
        'static,
        <Tx as MessageTx>::Key,
        <Tx as MessageTx>::PeerState,
        { can_peer_test::CALLERS + 1 },
        1,
    >,
>;

static BUFFERS: ConstStaticCell<Buffers> = ConstStaticCell::new(Buffers::new());
static CONTROLLERS: [StaticCell<McanCan>; BUSES] = [const { StaticCell::new() }; BUSES];
/// Received frames that wait while the server sends or runs a handler: 4 messages of 100 bytes, 2 KB of RAM.
static RX_QUEUES: [ConstStaticCell<RxQueue<RX_FRAMES, FRAME_LEN>>; BUSES] =
    [const { ConstStaticCell::new(RxQueue::new()) }; BUSES];
/// The server with its session table, built in place.
static SERVER: StaticCell<CanServer> = StaticCell::new();
/// The transceiver's STB pin, low (normal mode) for as long as the firmware runs; high (standby) with `peer-bus2`.
static STANDBY: StaticCell<Output<'static>> = StaticCell::new();

/// The CAN link: its server, and the controller to set up anew when the node id or the bit rate changes.
///
/// The link keeps its own node id and bit rate beside the settings: those also hold what a host stored for the next
/// boot.
pub struct CanLink {
    pub server: &'static mut CanServer,
    controllers: [&'static McanCan; BUSES],
    #[cfg(feature = "peer-both")]
    redundant: &'static can_peer_test::both::Can,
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
    /// The most frames that waited for one controller since the last call.
    pub fn rx_queue_peak(&self) -> usize {
        self.controllers.iter().map(|can| can.take_rx_queue_peak()).max().unwrap_or_default()
    }

    /// The controllers, for a task that watches their error state.
    pub fn controllers(&self) -> [&'static McanCan; BUSES] {
        self.controllers
    }

    /// Both controllers as one.
    #[cfg(feature = "peer-both")]
    pub fn redundant(&self) -> &'static can_peer_test::both::Can {
        self.redundant
    }

    /// Errors on the bus the controller saw since the last call.
    #[cfg(not(feature = "peer-both"))]
    pub fn bus_errors(&self) -> u8 {
        let [controller] = self.controllers;
        controller.lock(|can| can.error_counters().error_logging).unwrap_or_default()
    }

    /// Takes over the node id or the bit rate of `event`. The server moved the link to a new node id already.
    pub async fn take(&mut self, event: Event) {
        match event {
            Event::NodeId(kept) => self.own = kept.and_then(chorus::can_id),
            // silent with its id kept: nothing to set up
            Event::IdConflict(_) => {}
            Event::SetBitRate(rates) => {
                if let Some(rate) = chorus::bit_rate(rates) {
                    self.rate = rate;
                    self.trial = None;
                }
            }
            Event::TryBitRate(rates) => self.trial = chorus::bit_rate(rates),
            Event::ReturnBitRate => self.trial = None,
        }
        let wanted = (self.own, self.trial.unwrap_or(self.rate));
        // the end of a trial keeps the bit rate the controller is at already
        if wanted != self.running {
            self.reconfigure(wanted.0, wanted.1).await;
        }
    }

    /// Takes the controller off the bus and back with the filters of node `own` and the bit timing of `rate`. A node
    /// without a node id (`None`) takes only the frames to groups and to every node. The frames queued in the
    /// controller go out first (the answer to the request that asked for the change), for at most the send timeout.
    async fn reconfigure(&mut self, own: Option<CanNodeId>, rate: CanBitRate) {
        let Some(timing) = bit_timing(rate) else {
            cnt!(can_bit_rate_unknown: u32);
            warn!("can: bit rate unknown, not set");
            return;
        };
        for controller in self.controllers {
            let result = controller
                .reconfigure(|can| {
                    can.set_nominal_bit_timing(timing);
                    match own {
                        Some(own) => set_filters(can, &[CanFilter::to_node(own), CanFilter::MULTICAST]),
                        None => set_filters(can, &[CanFilter::MULTICAST]),
                    }
                })
                .await;
            if let Err(e) = result {
                cnt!(can_reconfigure_errors: u32);
                warn!("can: set-up failed: {}", e);
                return;
            }
        }
        self.running = (own, rate);
        info!("can: node {} at {}", own.map(CanNodeId::get), timing);
    }
}

/// The pins and the controller of the CAN link.
pub struct CanPeripherals {
    #[cfg(not(feature = "peer-bus2"))]
    pub tx: Peri<'static, peripherals::PD1>,
    #[cfg(not(feature = "peer-bus2"))]
    pub rx: Peri<'static, peripherals::PB8>,
    #[cfg(feature = "peer-bus2")]
    pub tx: Peri<'static, peripherals::PB6>,
    #[cfg(feature = "peer-bus2")]
    pub rx: Peri<'static, peripherals::PB5>,
    #[cfg(feature = "peer-both")]
    pub tx_2: Peri<'static, peripherals::PB6>,
    #[cfg(feature = "peer-both")]
    pub rx_2: Peri<'static, peripherals::PB5>,
    pub standby: Peri<'static, peripherals::PC13>,
    /// Tells when a frame started on the wire ([start_frame_clock]).
    pub tim3: Peri<'static, peripherals::TIM3>,
}

/// The nominal bit timing of `rate` from the 40 MHz FDCAN kernel clock (main.rs): 40 time quanta
/// (sync 1, seg1 32, seg2 7), sampled at 82.5 %. `None` for a rate this firmware doesn't know.
pub fn bit_timing(rate: CanBitRate) -> Option<NominalBitTiming> {
    let prescaler = match rate {
        CanBitRate::Kbps125 => 8,
        CanBitRate::Kbps250 => 4,
        CanBitRate::Kbps500 => 2,
        CanBitRate::Mbps1 => 1,
        CanBitRate::Newer(_) => return None,
    };
    NominalBitTiming::new(prescaler, 32, 7, 7).ok()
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

/// What the link starts with: from the settings, or fixed for a peer test with the second controller.
struct Start {
    node_id: u8,
    allocated: bool,
    policy: CanIdPolicy,
    bit_rate: CanBitRate,
}

impl Start {
    #[cfg(not(any(feature = "peer-bus2", feature = "peer-both")))]
    fn of(settings: &DeviceSettings) -> Self {
        Self {
            node_id: settings.can_node_id,
            allocated: settings.can_node_id_allocated,
            policy: settings.can_id_policy,
            bit_rate: settings.can_bit_rate,
        }
    }

    #[cfg(any(feature = "peer-bus2", feature = "peer-both"))]
    fn of(_settings: &DeviceSettings) -> Self {
        Self {
            node_id: NODE_ID_DEFAULT,
            allocated: false,
            policy: CanIdPolicy::Fixed,
            #[cfg(feature = "peer-bus2")]
            bit_rate: crate::bus2::BIT_RATE,
            #[cfg(feature = "peer-both")]
            bit_rate: crate::both::BIT_RATE,
        }
    }
}

/// Sets up `instance` for node `own` and puts it on the bus, without its interrupts.
fn start_controller(
    instances: &mut FdCanInstances,
    instance: FdCanInstance,
    timing: NominalBitTiming,
    data_phase: Option<DataPhase>,
    own: CanNodeId,
    rx_queue: &'static mut RxQueue<RX_FRAMES, FRAME_LEN>,
) -> McanCan {
    let can = unwrap!(instances.take_enabled(instance));
    let mut can = unwrap!(can.into_config_mode());
    can.set_nominal_bit_timing(timing);
    let format = if let Some(data) = data_phase {
        let tdc = unwrap!(TransceiverDelayCompensation::new(data.tdc_offset, 0));
        let timing = unwrap!(DataBitTiming::new(1, data.seg1, data.seg2, data.seg2));
        can.set_data_bit_timing(unwrap!(timing.with_tdc(tdc)));
        can.set_frame_transmit(FrameTransmissionConfig::AllowFdCanAndBRS);
        TxFormat::Fd { bit_rate_switching: true }
    } else {
        can.set_frame_transmit(FrameTransmissionConfig::ClassicCanOnly);
        TxFormat::Classic
    };
    can.set_timestamp_counter_source(TimestampSource::FromTIM3);
    // only extended data frames reach the 3-frame RX FIFO
    can.set_global_filter(
        GlobalFilter::default()
            .set_handle_standard_frames(NonMatchingFilter::Reject)
            .set_reject_remote_standard_frames(true)
            .set_reject_remote_extended_frames(true),
    );
    unwrap!(set_filters(
        &mut can,
        &[CanFilter::to_node(own), CanFilter::MULTICAST]
    ));
    let can = unwrap!(can.into_normal().map_err(|(e, _)| e));
    McanCan::new(can, format, rx_queue).with_timestamps(frame_clock)
}

/// Starts the controller (FDCAN1, FDCAN2 with `peer-bus2`, both with `peer-both`) at the bit rate of [Start] and builds
/// the server for its node id. A stored node id out of 1..=63 is replaced by [NODE_ID_DEFAULT], a bit rate this firmware
/// doesn't know (stored by a newer one) by 1 Mbit/s.
pub fn init(
    p: CanPeripherals,
    settings: &DeviceSettings,
) -> CanLink {
    let start = Start::of(settings);
    let standby = if cfg!(feature = "peer-bus2") { Level::High } else { Level::Low };
    STANDBY.init(Output::new(p.standby, standby, Speed::Low));
    start_frame_clock(p.tim3);
    #[cfg(not(feature = "peer-bus2"))]
    canzone::embassy::configure_pins!(tx: p.tx, rx: p.rx);
    #[cfg(feature = "peer-bus2")]
    crate::bus2::connect_pins(p.tx, p.rx);
    #[cfg(feature = "peer-both")]
    crate::bus2::connect_pins(p.tx_2, p.rx_2);
    let mut instances = unwrap!(FdCanInstances::new());
    let node_id = start.node_id;
    let kept = match CanNodeId::new(node_id) {
        Some(own) => chorus::kept_id(own, start.allocated),
        None => {
            cnt!(can_node_id_invalid: u32);
            warn!(
                "can: stored node id {} out of range, {} instead",
                node_id, NODE_ID_DEFAULT
            );
            chorus::kept_id(unwrap!(CanNodeId::new(NODE_ID_DEFAULT)), false)
        }
    };
    let own = unwrap!(chorus::can_id(kept));
    let (rate, timing) = match bit_timing(start.bit_rate) {
        Some(timing) => (start.bit_rate, timing),
        None => {
            cnt!(can_bit_rate_unknown: u32);
            warn!("can: stored bit rate unknown, 1 Mbit/s instead");
            (CanBitRate::Mbps1, unwrap!(bit_timing(CanBitRate::Mbps1)))
        }
    };
    let controllers: [&'static McanCan; BUSES] = core::array::from_fn(|bus| {
        let rx_queue = RX_QUEUES[bus].take();
        let can = start_controller(&mut instances, INSTANCES[bus], timing, DATA_PHASES[bus], own, rx_queue);
        &*CONTROLLERS[bus].init(can)
    });
    // SAFETY: both handlers below only call the driver's interrupt handler
    unsafe {
        cortex_m::peripheral::NVIC::unmask(embassy_stm32::pac::Interrupt::TIM16_FDCAN_IT0);
        cortex_m::peripheral::NVIC::unmask(embassy_stm32::pac::Interrupt::TIM17_FDCAN_IT1);
    }

    #[cfg(not(feature = "peer-both"))]
    let (tx, rx) = {
        let [can] = controllers;
        can.split()
    };
    #[cfg(feature = "peer-both")]
    let (redundant, tx, rx) = crate::both::join(controllers);
    let buffers = BUFFERS.take();
    let rx = FramedRx::<_, _, RxFramer<'_, Framing, CanSender, LEVELS>>::with_slots(
        // no address yet: the server gives the link its node id, a fixed one once the node listened for others
        CanSource::<_, SOURCES, LEVELS, Framing>::unaddressed(rx).with_groups(),
        &mut buffers.assembly,
        MAX_MESSAGE_LEN,
    );
    let seed = Instant::now().as_ticks() as u32;
    let tx = FramedTx::new(
        CanSink::anonymous(tx, AnonymousId::from_bits(seed)),
        &mut buffers.tx_frame,
    );
    info!("can: node {} at {}", own.get(), timing);
    let other = unwrap!(CanNodeId::new(crate::ww::OTHER_NODE));
    let server = Server::init_with_peers(
        SERVER.uninit(),
        can_peer_test::link_config(),
        tx,
        rx,
        EmbassyClock,
        (&mut buffers.scratch, &mut buffers.event_scratch),
        crate::ww::Medium::Can,
        (
            NoTimed,
            chorus::init(kept, start.policy, seed),
            Peers::new(can_peer_test::peer_link(other)),
        ),
    );
    CanLink {
        server,
        controllers,
        #[cfg(feature = "peer-both")]
        redundant,
        own: Some(own),
        rate,
        trial: None,
        running: (Some(own), rate),
    }
}

#[interrupt]
fn TIM16_FDCAN_IT0() {
    for instance in INSTANCES {
        wire_weaver_can_mcan::on_interrupt(instance, InterruptLine::Line0);
    }
}

#[interrupt]
fn TIM17_FDCAN_IT1() {
    for instance in INSTANCES {
        wire_weaver_can_mcan::on_interrupt(instance, InterruptLine::Line1);
    }
}
