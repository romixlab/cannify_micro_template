//! The API over CAN: FDCAN1 on the TCAN1044V transceiver (TX PD1, RX PB8, standby PC13), classic frames, served by
//! a second `ww_device` server beside USB (src/ww.rs runs both). The node id and the bit rate come from the settings
//! (`device.settings.can_node_id`, `can_bit_rate`), read once here at boot.
//!
//! The same server takes the bus requests (Chorus, src/chorus.rs) and takes part in discovery.
//!
//! WireWeaver frames have 29-bit identifiers: the controller keeps only extended data frames to this node, to a group
//! or to every node (`wire_weaver_can_mcan::set_filters`), and rejects the rest. The board has no bus terminator.

use cannify_micro_api::CanBitRate;
use cnt::cnt;
use defmt::{info, unwrap, warn};
use embassy_stm32::gpio::{Level, Output, Speed};
use embassy_stm32::{Peri, interrupt, peripherals};
use embassy_time::Instant;
use mcan::config::{GlobalFilter, NonMatchingFilter};
use mcan::{FdCanInstance, FdCanInstances, InterruptLine, NominalBitTiming};
use static_cell::{ConstStaticCell, StaticCell};
use wire_weaver_can_mcan::{McanCan, McanRx, McanTx, TxFormat, set_filters};
use ww_device::can::{CanSink, CanSource};
use ww_device::timed::NoTimed;
use ww_device::transport::RxFramer;
use ww_device::ww_link::CanFraming;
use ww_device::ww_link::can::{CLASSIC_FRAME_LEN, CanFilter, CanNodeId, CanSender};
use ww_device::{EmbassyClock, FramedRx, FramedTx, Server};
use ww_tap::NoTap;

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

/// The CAN server's buffers, in place in a static.
struct Buffers {
    tx_frame: [u8; CLASSIC_FRAME_LEN],
    assembly: [u8; LEVELS * MAX_MESSAGE_LEN + CLASSIC_FRAME_LEN],
    scratch: [u8; MAX_MESSAGE_LEN],
    event_scratch: [u8; MAX_MESSAGE_LEN],
}

impl Buffers {
    const fn new() -> Self {
        Self {
            tx_frame: [0; CLASSIC_FRAME_LEN],
            assembly: [0; LEVELS * MAX_MESSAGE_LEN + CLASSIC_FRAME_LEN],
            scratch: [0; MAX_MESSAGE_LEN],
            event_scratch: [0; MAX_MESSAGE_LEN],
        }
    }
}

/// The API served over CAN, with the board's node on the bus.
pub type CanServer = Server<
    'static,
    FramedTx<'static, CanSink<McanTx<'static>>>,
    FramedRx<
        'static,
        CanSource<McanRx<'static>, SOURCES, LEVELS>,
        NoTap,
        RxFramer<'static, CanFraming, CanSender, LEVELS>,
    >,
    EmbassyClock,
    crate::ww::Medium,
    HOSTS,
    NoTimed,
    crate::chorus::Bus,
>;

static BUFFERS: ConstStaticCell<Buffers> = ConstStaticCell::new(Buffers::new());
static CAN: StaticCell<McanCan> = StaticCell::new();
/// The server with its session table, built in place.
static SERVER: StaticCell<CanServer> = StaticCell::new();
/// The transceiver's STB pin, low (normal mode) for as long as the firmware runs.
static STANDBY: StaticCell<Output<'static>> = StaticCell::new();

/// The CAN link: its server, and the controller to set up anew when the node id or the bit rate changes.
pub struct CanLink {
    pub server: &'static mut CanServer,
    controller: &'static McanCan,
}

impl CanLink {
    /// Takes the controller off the bus and back with the filters of node `own` and the bit timing of `rate`. A node
    /// without a node id (`None`) takes only the frames to groups and to every node. The frames queued in the
    /// controller go out first (the answer to the request that asked for the change), for at most the send timeout.
    pub async fn reconfigure(&mut self, own: Option<CanNodeId>, rate: CanBitRate) {
        let Some(timing) = bit_timing(rate) else {
            cnt!(can_bit_rate_unknown: u32);
            warn!("can: bit rate unknown, not set");
            return;
        };
        let result = self
            .controller
            .reconfigure(|can| {
                can.set_nominal_bit_timing(timing);
                match own {
                    Some(own) => set_filters(can, &[CanFilter::to_node(own), CanFilter::MULTICAST]),
                    None => set_filters(can, &[CanFilter::MULTICAST]),
                }
            })
            .await;
        match result {
            Ok(()) => info!("can: node {} at {}", own.map(CanNodeId::get), timing),
            Err(e) => {
                cnt!(can_reconfigure_errors: u32);
                warn!("can: set-up failed: {}", e);
            }
        }
    }
}

/// The pins and the controller of the CAN link.
pub struct CanPeripherals {
    pub tx: Peri<'static, peripherals::PD1>,
    pub rx: Peri<'static, peripherals::PB8>,
    pub standby: Peri<'static, peripherals::PC13>,
}

/// The nominal bit timing of `rate` from the 12 MHz FDCAN kernel clock (main.rs): 12 time quanta of `12 / rate`
/// clocks each (sync 1, seg1 9, seg2 2), sampled at 83 %. `None` for a rate this firmware doesn't know.
pub fn bit_timing(rate: CanBitRate) -> Option<NominalBitTiming> {
    let prescaler = match rate {
        CanBitRate::Kbps125 => 8,
        CanBitRate::Kbps250 => 4,
        CanBitRate::Kbps500 => 2,
        CanBitRate::Mbps1 => 1,
        CanBitRate::Newer(_) => return None,
    };
    NominalBitTiming::new(prescaler, 9, 2, 2).ok()
}

/// Starts FDCAN1 at the bit rate of the settings and builds the server for node `node_id`. A stored node id out of
/// 1..=63 is replaced by [NODE_ID_DEFAULT], a bit rate this firmware doesn't know (stored by a newer one) by 1 Mbit/s.
pub fn init(
    p: CanPeripherals,
    node_id: u8,
    rate: CanBitRate,
    link_config: ww_device::LinkConfig<'static>,
) -> CanLink {
    STANDBY.init(Output::new(p.standby, Level::Low, Speed::Low));
    mcan::embassy::configure_pins!(tx: p.tx, rx: p.rx);
    let mut instances = unwrap!(FdCanInstances::new());
    let can = unwrap!(instances.take_enabled(FdCanInstance::FdCan1));
    let mut can = unwrap!(can.into_config_mode());
    let own = match CanNodeId::new(node_id) {
        Some(own) => own,
        None => {
            cnt!(can_node_id_invalid: u32);
            warn!(
                "can: stored node id {} out of range, {} instead",
                node_id, NODE_ID_DEFAULT
            );
            unwrap!(CanNodeId::new(NODE_ID_DEFAULT))
        }
    };
    let timing = bit_timing(rate).unwrap_or_else(|| {
        cnt!(can_bit_rate_unknown: u32);
        warn!("can: stored bit rate unknown, 1 Mbit/s instead");
        unwrap!(bit_timing(CanBitRate::Mbps1))
    });
    can.set_nominal_bit_timing(timing);
    // only extended data frames reach the 3-frame RX FIFO
    can.set_global_filter(
        GlobalFilter::default()
            .set_handle_standard_frames(NonMatchingFilter::Reject)
            .set_reject_remote_standard_frames(true)
            .set_reject_remote_extended_frames(true),
    );
    can.set_automatic_bus_off_recovery(true);
    unwrap!(set_filters(
        &mut can,
        &[CanFilter::to_node(own), CanFilter::MULTICAST]
    ));
    let can = unwrap!(can.into_normal().map_err(|(e, _)| e));
    let can = CAN.init(McanCan::new(can, TxFormat::Classic));
    // SAFETY: both handlers below only call the driver's interrupt handler
    unsafe {
        cortex_m::peripheral::NVIC::unmask(embassy_stm32::pac::Interrupt::TIM16_FDCAN_IT0);
        cortex_m::peripheral::NVIC::unmask(embassy_stm32::pac::Interrupt::TIM17_FDCAN_IT1);
    }

    let (tx, rx) = can.split();
    let buffers = BUFFERS.take();
    let rx = FramedRx::<_, _, RxFramer<'_, CanFraming, CanSender, LEVELS>>::with_slots(
        CanSource::<_, SOURCES, LEVELS>::new(rx, own).with_groups(),
        &mut buffers.assembly,
        MAX_MESSAGE_LEN,
    );
    let tx = FramedTx::new(CanSink::new(tx, own), &mut buffers.tx_frame);
    info!("can: node {} at {}", own.get(), timing);
    let seed = Instant::now().as_ticks() as u32;
    let server = Server::init_with(
        SERVER.uninit(),
        link_config,
        tx,
        rx,
        EmbassyClock,
        (&mut buffers.scratch, &mut buffers.event_scratch),
        crate::ww::Medium::Can,
        NoTimed,
        crate::chorus::init(own, seed),
    );
    CanLink {
        server,
        controller: can,
    }
}

#[interrupt]
fn TIM16_FDCAN_IT0() {
    wire_weaver_can_mcan::on_interrupt(FdCanInstance::FdCan1, InterruptLine::Line0);
}

#[interrupt]
fn TIM17_FDCAN_IT1() {
    wire_weaver_can_mcan::on_interrupt(FdCanInstance::FdCan1, InterruptLine::Line1);
}
