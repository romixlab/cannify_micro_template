//! The board on the bus (Chorus): its node of `cannify_micro_bus_api::CannifyMicroBus` and its part in discovery,
//! served by the CAN server of src/can.rs beside the point-to-point requests.
//!
//! A bus request names a role by its `ww_global` id; the node finds the role in this firmware's API (`leds`,
//! `ww_indication::Indication`) and runs the same handlers as a request over USB, so a write of `mode` to the group
//! `lamps` sets D14 on every board of the group. docs/add-your-own-function.md shows how to add a role.
//!
//! Discovery sends a heartbeat every second, answers a host's roll call, and takes a node id or a bit rate that a
//! host gives this board by its unique id. [apply] keeps them in the settings, and the server task sets the controller
//! up for them at once (`CanLink::reconfigure`): a bit rate of the whole bus at the shared time the host chose.

use bedrock_sync::State;
use cannify_micro_api::CanBitRate;
use cnt::cnt;
use defmt::{info, warn};
use static_cell::{ConstStaticCell, StaticCell};
use wire_weaver::shrink_wrap::UNib32;
use ww_chorus::Node;
use ww_chorus::discovery::{Event, NodeConfig, NodeDiscovery};
use ww_chorus::ww_chorus_api::{BusBitRates, Membership, NodeId, Rank, UniqueId};
use ww_client_server::held::SharedTime;
use ww_device::chorus::{Chorus, Discovering};
use ww_device::ww_link::can::{CanNodeId, LAST_NODE};
use ww_si::origins::UnixMicros;

use crate::ww::ServerState;

/// Groups the node can be in at once.
const GROUPS: usize = 2;
/// Sync points of the bus API the node keeps a count for.
const SYNCS: usize = 1;
/// The longest bus request the node keeps, for one that waits for a shared time.
const REQUEST_LEN: usize = 64;
/// Bus requests that wait for a shared time at once.
const AT: usize = 2;
/// This board's rank in `lamps`. Ranks matter only to a `WriteEach`, which gives each rank its own value: boards that
/// take one need a rank each, from their settings for example.
const LAMPS_RANK: u8 = 0;

/// The node's state: the role table of the codegen, its groups, the requests that wait.
pub type BoardNode = Node<GROUPS, SYNCS, REQUEST_LEN, AT>;
/// What the CAN server takes for the bus: the node and its discovery.
pub type Bus = Chorus<
    'static,
    fn() -> SharedTime,
    GROUPS,
    SYNCS,
    REQUEST_LEN,
    AT,
    Discovering<'static, 'static>,
>;

static NODE: ConstStaticCell<BoardNode> = ConstStaticCell::new(
    Node::new(ServerState::CHORUS).in_group(ServerState::CHORUS_LAMPS.first, LAMPS_RANK),
);
static DISCOVERY: StaticCell<NodeDiscovery<'static>> = StaticCell::new();
/// The groups the heartbeat's node info names: the same as [NODE]'s.
static MEMBERSHIPS: [Membership; 1] = [Membership {
    group: ServerState::CHORUS_LAMPS.first,
    rank: Rank::new(LAMPS_RANK),
}];

/// The node and its discovery, for the server of node `own`. The chip's unique id names the board to a host that gives
/// it another node id or bit rate; `seed` varies the random waits of two boards that start together.
pub fn init(own: CanNodeId, seed: u32) -> Bus {
    let uid = embassy_stm32::uid::uid();
    let mut unique_id = [0; 16];
    unique_id[..uid.len()].copy_from_slice(&uid[..]);
    let discovery = DISCOVERY.init(NodeDiscovery::new(
        NodeConfig {
            unique_id: UniqueId(unique_id),
            api_hash: crate::ww::api_hash(),
            bus_wire: cannify_micro_bus_api::CANNIFY_MICRO_BUS_WIRE_VERSION,
            firmware: crate::ww::firmware_version(),
            groups: &MEMBERSHIPS,
            max_node_id: NodeId(UNib32(u32::from(LAST_NODE))),
            heartbeat_period: ww_si::Millis::new(1000),
            can_run_at: |rates| bit_rate(rates).is_some(),
        },
        Some(NodeId(UNib32(u32::from(own.get())))),
        None,
        seed,
    ));
    Chorus::new(NODE.take(), shared as fn() -> SharedTime).with_discovery(discovery)
}

/// The node id the node has now, `None` while it waits for the allocator.
pub fn own(bus: &mut Bus) -> Option<CanNodeId> {
    let node = bus.discovery().node()?;
    u8::try_from(node.0.0).ok().and_then(CanNodeId::new)
}

/// The board's shared time (src/sync.rs), for requests that run at a shared time.
fn shared() -> SharedTime {
    let Some(now) = crate::sync::SYNC.shared_now() else {
        return SharedTime::Free;
    };
    let at = UnixMicros::from_raw(now.us);
    match crate::sync::SYNC.state() {
        State::Locked => SharedTime::Locked(at),
        State::Holdover => SharedTime::Holdover(at),
        State::Free | State::Acquiring => SharedTime::Free,
    }
}

/// Keeps what discovery told the node in the settings, written once they settle. The server already moved the
/// link to a new node id; the caller sets the controller's filters and bit timing.
pub fn apply(event: Event, settings: &mut crate::settings::SettingsStore) {
    match event {
        Event::NodeId(Some(node)) => match u8::try_from(node.0.0).ok().and_then(CanNodeId::new) {
            Some(own) => {
                cnt!(bus_node_id_changes: u32);
                info!("chorus: node id {}, kept", own.get());
                settings.set(|s| s.can_node_id = own.get());
            }
            None => {
                cnt!(bus_node_id_refused: u32);
                warn!("chorus: node id {} out of range, not kept", node.0.0);
            }
        },
        Event::NodeId(None) => {
            cnt!(bus_node_id_lost: u32);
            warn!("chorus: node id lost to another board, asking the allocator");
        }
        Event::SetBitRate(rates) | Event::SwitchBitRate(rates) => match bit_rate(rates) {
            Some(rate) => {
                cnt!(bus_bit_rate_changes: u32);
                info!("chorus: bit rate {} b/s, kept", rates.nominal.get());
                settings.set(|s| s.can_bit_rate = rate);
            }
            // discovery refuses such a rate already (`can_run_at`)
            None => {
                cnt!(bus_bit_rate_refused: u32);
                warn!("chorus: bit rate {} b/s not supported", rates.nominal.get());
            }
        },
    }
}

/// The settings' bit rate of `rates`: classic CAN only, at one of the rates of [crate::can::bit_timing].
fn bit_rate(rates: BusBitRates) -> Option<CanBitRate> {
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
