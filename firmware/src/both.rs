//! The CAN peer test over both controllers at once (feature `peer-both`): redundant CAN, every frame on both buses, the
//! first copy counts (`ww_device::can::redundant`). FDCAN1 with its transceiver as in the usual build (src/can.rs), and
//! FDCAN2 on the wire of `peer-bus2` (src/bus2.rs).
//!
//! The node id and the bit rates are fixed at build time; the settings in flash are not used. Both boards need the same
//! rate:
//!
//! | Feature | Frames | Nominal | Data |
//! |---|---|---|---|
//! | `both-500k` | classic | 500 kbit/s | |
//! | `both-fd-2m` | CAN FD | 500 kbit/s | 2 Mbit/s |

use can_peer_test::both::{self, Can, Errors, Rx, Tx};
use cannify_micro_api::CanBitRate;
use canzone::FdCanInstance;
use defmt::unwrap;
use embassy_executor::InterruptExecutor;
use embassy_stm32::interrupt;
use embassy_stm32::interrupt::{InterruptExt, Priority};
use static_cell::StaticCell;
use wire_weaver_can_mcan::McanCan;

use crate::can::DataPhase;

#[cfg(feature = "peer-bus2")]
compile_error!("peer-both and peer-bus2 are two tests: build one of them");

pub use can_peer_test::both::BUSES;

/// The controllers of bus 1 and bus 2. They share both interrupt lines and the 40 MHz kernel clock.
pub const INSTANCES: [FdCanInstance; BUSES] = [FdCanInstance::FdCan1, FdCanInstance::FdCan2];

/// The nominal bit rate of both buses.
pub const BIT_RATE: CanBitRate = CanBitRate::Kbps500;

/// The data phase of each bus, `None` for classic frames.
pub const DATA_PHASES: [Option<DataPhase>; BUSES] = if cfg!(feature = "both-fd-2m") {
    // bus 1: 20 tq, sampled at 85 %, the second sample point there too
    let transceiver = DataPhase { seg1: 16, seg2: 3, tdc_offset: 17 };
    [Some(transceiver), Some(crate::bus2::FD_2M)]
} else {
    [None, None]
};

static CAN: StaticCell<Can> = StaticCell::new();
/// Runs [run_task] over everything in thread mode, where a pass of the server takes 5 ms and more.
static EXECUTOR: InterruptExecutor = InterruptExecutor::new();

/// Makes one CAN driver of the controllers and starts the task that takes late frames back. Call it once.
pub fn join(controllers: [&'static McanCan; BUSES]) -> (&'static Can, Tx, Rx) {
    let [bus_1, bus_2] = controllers;
    let ((tx_1, rx_1), (tx_2, rx_2)) = (bus_1.split_redundant(), bus_2.split_redundant());
    let can: &'static Can = CAN.init(both::new([tx_1, tx_2]));
    let (tx, rx) = both::split(can, [rx_1, rx_2]);
    // below the CAN, USB and timer interrupts, which are at the highest priority
    interrupt::CEC.set_priority(Priority::P2);
    EXECUTOR.start(interrupt::CEC).spawn(unwrap!(run_task(can)));
    (can, tx, rx)
}

/// The interrupt of the CEC peripheral, which this firmware doesn't use.
#[interrupt]
unsafe fn CEC() {
    // SAFETY: called from the interrupt the executor was started with, nowhere else
    unsafe { EXECUTOR.on_interrupt() }
}

#[embassy_executor::task]
async fn run_task(can: &'static Can) {
    can.run().await;
}

/// Counts what happens on each bus.
#[embassy_executor::task]
pub async fn watch_task(can: &'static Can, controllers: [&'static McanCan; BUSES]) {
    both::watch(can, || controllers.map(Errors::of)).await;
}
