//! The board on the bus: its node id, its unique id and the bit rates it can run at.

use cannify_micro_api::CanBitRate;
use wire_weaver::shrink_wrap::UNib32;
use wire_weaver::ww_version::Version;
use ww_chorus::discovery::{IdPolicy, KeptId, NodeConfig};
use ww_chorus::ww_chorus_api::{BusBitRates, Membership, NodeId, UniqueId};
use ww_device::ww_link::can::{CanNodeId, LAST_NODE};

/// What tells one program of the board from the other on the bus.
pub struct Program {
    /// The hash of its API without doc strings.
    pub api_hash: &'static [u8],
    /// Its version.
    pub firmware: Version<'static>,
    /// The groups it is in.
    pub groups: &'static [Membership],
    /// Whether its node id is fixed.
    pub id_policy: IdPolicy,
    /// The bit rates it takes when a host changes them.
    pub can_run_at: fn(BusBitRates) -> bool,
}

/// What the board tells about itself in discovery. The unique id is the chip's, the same in both programs.
pub fn node_config(program: Program) -> NodeConfig<'static> {
    let uid = embassy_stm32::uid::uid();
    let mut unique_id = [0; 16];
    unique_id[..uid.len()].copy_from_slice(&uid[..]);
    NodeConfig {
        unique_id: UniqueId(unique_id),
        api_hash: program.api_hash,
        bus_wire: cannify_micro_bus_api::CANNIFY_MICRO_BUS_WIRE_VERSION,
        firmware: program.firmware,
        groups: program.groups,
        serial: Some(embassy_stm32::uid::uid_hex()),
        max_node_id: NodeId(UNib32(u32::from(LAST_NODE))),
        id_policy: program.id_policy,
        heartbeat_period: ww_si::Millis::new(1000),
        can_run_at: program.can_run_at,
    }
}

/// The node id `own` as the settings keep it, with who gave it.
pub fn kept_id(own: CanNodeId, allocated: bool) -> KeptId {
    let node = NodeId(UNib32(u32::from(own.get())));
    if allocated {
        KeptId::allocated(node)
    } else {
        KeptId::set(node)
    }
}

/// The node id of `kept` on CAN, `None` out of 1..=63.
pub fn can_id(kept: KeptId) -> Option<CanNodeId> {
    u8::try_from(kept.node.0.0).ok().and_then(CanNodeId::new)
}

/// The settings' bit rate of `rates`: classic CAN only, at one of the rates of [`crate::can::bit_timing`]. The node
/// refuses any other, 800 kbit/s for example, and then the whole bus stays at its bit rate.
pub fn bit_rate(rates: BusBitRates) -> Option<CanBitRate> {
    if rates.data.is_some() {
        return None;
    }
    match rates.nominal.get() {
        125_000 => Some(CanBitRate::Kbps125),
        250_000 => Some(CanBitRate::Kbps250),
        500_000 => Some(CanBitRate::Kbps500),
        1_000_000 => Some(CanBitRate::Mbps1),
        _ => None,
    }
}

/// `rate` in bits per second, `None` for a rate this program doesn't know.
pub fn bits_per_second(rate: CanBitRate) -> Option<u32> {
    match rate {
        CanBitRate::Kbps125 => Some(125_000),
        CanBitRate::Kbps250 => Some(250_000),
        CanBitRate::Kbps500 => Some(500_000),
        CanBitRate::Mbps1 => Some(1_000_000),
        CanBitRate::Newer(_) => None,
    }
}
