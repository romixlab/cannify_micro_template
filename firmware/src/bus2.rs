//! The CAN peer test over the second controller (feature `peer-bus2`): FDCAN2 with PB6 (TX) and PB5 (RX) joined on one
//! wire without transceivers, one pull-up to 3.3 V for the whole bus and a common GND. FDCAN1 stays off, its
//! transceiver in standby, its pins as the reset leaves them (src/can.rs).
//!
//! The node id and the bit rate are fixed at build time; the settings in flash are not used. Both boards need the same
//! rate:
//!
//! | Feature | Frames | Nominal | Data |
//! |---|---|---|---|
//! | `bus2-125k` | classic | 125 kbit/s | |
//! | `bus2-500k` | classic | 500 kbit/s | |
//! | `bus2-1m` | classic | 1 Mbit/s | |
//! | `bus2-fd-1m` | CAN FD | 500 kbit/s | 1 Mbit/s |
//! | `bus2-fd-2m` | CAN FD | 500 kbit/s | 2 Mbit/s |

use cannify_micro_api::CanBitRate;
use canzone::FdCanInstance;
use embassy_stm32::{Peri, peripherals};

use crate::can::DataPhase;

/// The controller on the wire. It shares both interrupt lines and the 40 MHz kernel clock with FDCAN1.
pub const INSTANCE: FdCanInstance = FdCanInstance::FdCan2;

const RATES: usize = cfg!(feature = "bus2-125k") as usize
    + cfg!(feature = "bus2-500k") as usize
    + cfg!(feature = "bus2-1m") as usize
    + cfg!(feature = "bus2-fd-1m") as usize
    + cfg!(feature = "bus2-fd-2m") as usize;
const _: () = assert!(RATES == 1, "build with exactly one bus2-* rate");

/// The nominal bit rate.
pub const BIT_RATE: CanBitRate = if cfg!(feature = "bus2-125k") {
    CanBitRate::Kbps125
} else if cfg!(feature = "bus2-1m") {
    CanBitRate::Mbps1
} else {
    CanBitRate::Kbps500
};

/// The data phase, `None` for classic frames. Both rates are sampled at 75 %, the second sample point there too.
pub const DATA_PHASE: Option<DataPhase> = if cfg!(feature = "bus2-fd-1m") {
    // 40 tq
    Some(DataPhase { seg1: 29, seg2: 10, tdc_offset: 30 })
} else if cfg!(feature = "bus2-fd-2m") {
    // 20 tq
    Some(DataPhase { seg1: 14, seg2: 5, tdc_offset: 15 })
} else {
    None
};

/// Connects the pins to FDCAN2. The other board drives the same wire, so TX must never be push-pull: embassy's
/// `set_as_af` writes the output type before the mode, and the pin is analog until then.
pub fn connect_pins(tx: Peri<'static, peripherals::PB6>, rx: Peri<'static, peripherals::PB5>) {
    canzone::embassy::configure_pins!(tx_open_drain: tx, rx: rx);
    // a push-pull pin stops here, before the controller starts
    let is_open_drain =
        embassy_stm32::pac::GPIOB.otyper().read().ot(6) == embassy_stm32::pac::gpio::vals::Ot::OPEN_DRAIN;
    defmt::assert!(is_open_drain, "PB6 is push-pull on the shared wire");
}
