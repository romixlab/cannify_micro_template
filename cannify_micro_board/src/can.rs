//! FDCAN1 on the TCAN1044V transceiver (TX PD1, RX PB8, standby PC13): the bit timing, the filters, the framing.
//!
//! WireWeaver frames have 29-bit identifiers: the controller keeps only extended data frames to this node, to its
//! groups or to every node (`wire_weaver_can_mcan::set_filters`), and rejects the rest. The board has no bus terminator.

use cannify_micro_api::CanBitRate;
use canzone::config::{GlobalFilter, NonMatchingFilter, TimestampSource};
use canzone::{
    ConfigMode, FdCan, FdCanInstance, FdCanInstances, InterruptLine, NominalBitTiming,
    NormalOperationMode,
};
use embassy_stm32::gpio::{Level, Output, Speed};
use embassy_stm32::{Peri, interrupt, peripherals};
use static_cell::StaticCell;
use wire_weaver_can_mcan::{McanCan, McanRx, McanTx, set_filters};
use ww_device::can::{CanSink, CanSource};
use ww_device::transport::RxFramer;
use ww_device::ww_link::CanFraming;
use ww_device::ww_link::can::{AnonymousId, CLASSIC_FRAME_LEN, CanFilters, CanNodeId, CanSender};
use ww_device::{FramedRx, FramedTx};
use ww_tap::NoTap;

/// The node id of a board whose settings have none.
pub const NODE_ID_DEFAULT: u8 = 16;
/// Priority classes kept apart (`CanSource`'s `LEVELS`).
pub const LEVELS: usize = 3;
/// Node ids with a count table entry: every id, so that any host may connect (a host is node 63 by default).
pub const SOURCES: usize = 64;
/// The 29-bit filters of the STM32G0's controller.
pub const FILTERS_MAX: usize = 8;

/// The sending side of the CAN link.
pub type Tx = FramedTx<'static, CanSink<McanTx<'static>>>;
/// The receiving side of the CAN link.
pub type Rx = FramedRx<
    'static,
    CanSource<McanRx<'static>, SOURCES, LEVELS>,
    NoTap,
    RxFramer<'static, CanFraming, CanSender, LEVELS>,
>;

/// The transceiver's STB pin, low (normal mode) for as long as the program runs.
static STANDBY: StaticCell<Output<'static>> = StaticCell::new();

/// The pins of the CAN link.
pub struct CanPins {
    /// To the transceiver's TXD.
    pub tx: Peri<'static, peripherals::PD1>,
    /// From the transceiver's RXD.
    pub rx: Peri<'static, peripherals::PB8>,
    /// The transceiver's STB.
    pub standby: Peri<'static, peripherals::PC13>,
}

/// Bytes the buffer that assembles messages of up to `message_len_max` bytes takes.
pub const fn assembly_len(message_len_max: usize) -> usize {
    LEVELS * message_len_max + CLASSIC_FRAME_LEN
}

/// The nominal bit timing of `rate` from the 40 MHz FDCAN kernel clock ([`crate::clock::config`]): 40 time quanta
/// (sync 1, seg1 32, seg2 7), sampled at 82.5 %. `None` for a rate this program doesn't know.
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

/// What the controller takes for the node: the frames to `own`, to every node and to the groups `groups`.
pub fn filters_of(
    own: Option<CanNodeId>,
    groups: impl IntoIterator<Item = u8>,
) -> CanFilters<FILTERS_MAX> {
    CanFilters::of_node(own, groups)
}

/// Takes the transceiver out of standby and puts FDCAN1 on the bus, with frame stamps from `stamps`.
///
/// Call it once: it takes the controller. Hand the driver made from the result to [`enable_interrupts`] next.
pub fn start(
    pins: CanPins,
    timing: NominalBitTiming,
    filters: &CanFilters<FILTERS_MAX>,
    stamps: TimestampSource,
) -> Result<FdCan<NormalOperationMode>, wire_weaver_can_mcan::Error> {
    STANDBY.init(Output::new(pins.standby, Level::Low, Speed::Low));
    canzone::embassy::configure_pins!(tx: pins.tx, rx: pins.rx);
    let mut instances = FdCanInstances::new()?;
    let can = instances.take_enabled(FdCanInstance::FdCan1)?;
    let mut can = can.into_config_mode().map_err(|(e, _)| e)?;
    can.set_nominal_bit_timing(timing);
    can.set_timestamp_counter_source(stamps);
    // only extended data frames reach the 3-frame RX FIFO
    can.set_global_filter(
        GlobalFilter::default()
            .set_handle_standard_frames(NonMatchingFilter::Reject)
            .set_reject_remote_standard_frames(true)
            .set_reject_remote_extended_frames(true),
    );
    set_filters(&mut can, filters.as_slice())?;
    Ok(can.into_normal().map_err(|(e, _)| e)?)
}

/// Lets the interrupts of FDCAN1 through, for the driver `_can` that now has the controller.
pub fn enable_interrupts(_can: &'static McanCan) {
    // SAFETY: both handlers below only call the driver's interrupt handler
    unsafe {
        cortex_m::peripheral::NVIC::unmask(embassy_stm32::pac::Interrupt::TIM16_FDCAN_IT0);
        cortex_m::peripheral::NVIC::unmask(embassy_stm32::pac::Interrupt::TIM17_FDCAN_IT1);
    }
}

/// The framing on both sides of `can`, for messages of up to `message_len_max` bytes.
///
/// `assembly` has [`assembly_len`] bytes. The link has no address yet: the server gives it the node id. `seed` varies
/// the anonymous id until then.
pub fn framed(
    can: &'static McanCan,
    tx_frame: &'static mut [u8; CLASSIC_FRAME_LEN],
    assembly: &'static mut [u8],
    message_len_max: usize,
    seed: u32,
) -> (Tx, Rx) {
    let (tx, rx) = can.split();
    let rx = FramedRx::<_, _, RxFramer<'_, CanFraming, CanSender, LEVELS>>::with_slots(
        CanSource::<_, SOURCES, LEVELS>::unaddressed(rx).with_groups(),
        assembly,
        message_len_max,
    );
    let tx = FramedTx::new(
        CanSink::anonymous(tx, AnonymousId::from_bits(seed)),
        tx_frame,
    );
    (tx, rx)
}

/// The settings of [`reconfigure`], written while the controller is off the bus.
fn set_up(
    can: &mut FdCan<ConfigMode>,
    timing: NominalBitTiming,
    filters: &CanFilters<FILTERS_MAX>,
) -> Result<(), wire_weaver_can_mcan::Error> {
    can.set_nominal_bit_timing(timing);
    set_filters(can, filters.as_slice())
}

/// [`reconfigure`] for a program without an executor: it spins meanwhile.
#[cfg(feature = "blocking")]
pub fn reconfigure_blocking(
    can: &McanCan,
    timing: NominalBitTiming,
    filters: &CanFilters<FILTERS_MAX>,
) -> Result<(), wire_weaver_can_mcan::Error> {
    can.reconfigure_blocking(|can| set_up(can, timing, filters))
}

/// Takes the controller off the bus and back with `filters` and `timing`. The frames queued in the controller go out
/// first (the answer to the request that asked for the change), for at most the send timeout.
pub async fn reconfigure(
    can: &McanCan,
    timing: NominalBitTiming,
    filters: &CanFilters<FILTERS_MAX>,
) -> Result<(), wire_weaver_can_mcan::Error> {
    can.reconfigure(|can| set_up(can, timing, filters)).await
}

#[interrupt]
fn TIM16_FDCAN_IT0() {
    wire_weaver_can_mcan::on_interrupt(FdCanInstance::FdCan1, InterruptLine::Line0);
}

#[interrupt]
fn TIM17_FDCAN_IT1() {
    wire_weaver_can_mcan::on_interrupt(FdCanInstance::FdCan1, InterruptLine::Line1);
}
