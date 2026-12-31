//! The board on the bus (Chorus): its node of `cannify_micro_bus_api::CannifyMicroBus` and its part in discovery,
//! served by the CAN server of src/can.rs beside the point-to-point requests.
//!
//! A bus request names a role by its `ww_global` id; the node finds the role in this firmware's API (`leds`,
//! `ww_indication::Indication`) and runs the same handlers as a request over USB, so a write of `mode` to the group
//! `lamps` sets D14 on every board of the group. docs/add-your-own-function.md shows how to add a role.
//!
//! Discovery sends a heartbeat every second, answers a host's roll call, and takes a node id or a bit rate that a
//! host gives this board by its unique id. [keep] keeps them in the settings, and `CanLink::take` (src/can.rs) sets the
//! controller up for them at once. A bit rate of the whole bus comes at the shared time the host chose, on trial: it is
//! kept only once every board is there.
//!
//! The bus also gives the board the time: one board or host is the time leader, and the others steer the shared clock
//! (src/sync.rs) by the start of its frames, a few µs apart. The board is the master itself when its clock is the best
//! one, for example while a PC steers it over USB.
//!
//! An id a person set is fixed, one the allocator gave may move (`device.settings.can_id_policy` overrides both). With
//! a fixed id the board listens for a heartbeat period and a half before it uses the id. When another board has it, the
//! board falls silent and D14 blinks fast ([conflict], src/ww/leds.rs).

use bedrock_sync::State;
use bedrock_sync::bus::BusSync;
use cannify_micro_api::{CanBitRate, CanIdPolicy};
use cnt::cnt;
use defmt::{error, info, warn};
use static_cell::{ConstStaticCell, StaticCell};
use wire_weaver::shrink_wrap::UNib32;
use ww_chorus::Node;
use ww_chorus::discovery::{Event, IdPolicy, KeptId, NodeConfig, NodeDiscovery};
use ww_chorus::time::{NodeTime, PERIOD};
use ww_chorus::ww_chorus_api::{BusBitRates, IdOrigin, Membership, NodeId, Rank, UniqueId};
use ww_client_server::held::SharedTime;
use ww_device::chorus::{Chorus, ChorusTiming, Discovering};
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
/// What the CAN server takes for the bus: the node, its discovery and its part in the bus's time.
pub type Bus = ChorusTiming<
    'static,
    fn() -> SharedTime,
    GROUPS,
    SYNCS,
    REQUEST_LEN,
    AT,
    Discovering<'static, 'static>,
    BusSync,
>;

static NODE: ConstStaticCell<BoardNode> = ConstStaticCell::new(
    Node::new(ServerState::CHORUS).in_group(ServerState::CHORUS_LAMPS.first, LAMPS_RANK),
);
static TIME: ConstStaticCell<NodeTime> = ConstStaticCell::new(NodeTime::new(PERIOD));
static DISCOVERY: StaticCell<NodeDiscovery<'static>> = StaticCell::new();
/// The groups the heartbeat's node info names: the same as [NODE]'s.
static MEMBERSHIPS: [Membership; 1] = [Membership {
    group: ServerState::CHORUS_LAMPS.first,
    rank: Rank::new(LAMPS_RANK),
}];

/// The numbers of the groups the node is in, for the controller's filters.
pub fn groups() -> impl Iterator<Item = u8> {
    MEMBERSHIPS.iter().map(|membership| membership.group.0)
}

/// The node and its discovery, for a board that kept the node id `kept`. The chip's unique id names the board to a host that gives
/// it another node id or bit rate; `seed` varies the random waits of two boards that start together.
pub fn init(kept: KeptId, policy: CanIdPolicy, seed: u32) -> Bus {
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
            serial: Some(embassy_stm32::uid::uid_hex()),
            max_node_id: NodeId(UNib32(u32::from(LAST_NODE))),
            id_policy: match policy {
                CanIdPolicy::Fixed => IdPolicy::Fixed,
                CanIdPolicy::Movable => IdPolicy::Movable,
                // one of a newer firmware's: the default
                CanIdPolicy::ByOrigin | CanIdPolicy::Newer(_) => IdPolicy::ByOrigin,
            },
            heartbeat_period: ww_si::Millis::new(1000),
            can_run_at: |rates| bit_rate(rates).is_some(),
        },
        Some(kept),
        None,
        seed,
    ));
    Chorus::new(NODE.take(), shared as fn() -> SharedTime)
        .with_discovery(discovery)
        .with_time(TIME.take(), BusSync(&crate::sync::SYNC))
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

/// Another board uses this board's fixed node id: the board is silent until a person gives it one.
pub fn conflict(bus: &mut Bus) -> bool {
    bus.discovery().conflict().is_some()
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

/// Keeps in the settings what discovery says to keep, written at once: the rest of the bus counts on it, also when the
/// board resets a moment later. A bit rate on trial is not kept: a board that resets meanwhile comes back at the old
/// one, as the rest of the bus does.
pub async fn keep(event: Event, settings: &mut crate::settings::SettingsStore) {
    match event {
        // discovery refuses an id out of range already (`max_node_id`)
        Event::NodeId(Some(kept)) => {
            let Some(own) = can_id(kept) else {
                cnt!(bus_node_id_refused: u32);
                return;
            };
            cnt!(bus_node_id_changes: u32);
            let allocated = kept.origin == IdOrigin::Allocated;
            info!(
                "chorus: node id {}, kept (from the allocator: {})",
                own.get(),
                allocated
            );
            settings.set(|s| {
                s.can_node_id = own.get();
                s.can_node_id_allocated = allocated;
            });
            write_now(settings).await;
        }
        Event::NodeId(None) => {
            cnt!(bus_node_id_lost: u32);
            warn!("chorus: node id lost to another board, asking the allocator");
        }
        Event::IdConflict(node) => {
            cnt!(bus_node_id_conflicts: u32);
            error!(
                "chorus: another board has the fixed node id {}, silent until a person sets one",
                node.0.0
            );
        }
        Event::OwnIdHeard(node) => {
            cnt!(bus_own_id_heard: u32);
            warn!(
                "chorus: another board sent from the node id {}, kept for now",
                node.0.0
            );
        }
        Event::SetBitRate(rates) => {
            let Some(rate) = bit_rate(rates) else {
                cnt!(bus_bit_rate_refused: u32);
                return;
            };
            cnt!(bus_bit_rate_changes: u32);
            info!("chorus: bit rate {} b/s, kept", rates.nominal.get());
            settings.set(|s| s.can_bit_rate = rate);
            write_now(settings).await;
        }
        Event::TryBitRate(rates) => {
            cnt!(bus_bit_rate_trials: u32);
            info!("chorus: bit rate {} b/s, on trial", rates.nominal.get());
        }
        Event::ReturnBitRate => {
            cnt!(bus_bit_rate_returns: u32);
            warn!("chorus: bit rate trial failed, back to the old one");
        }
    }
}

/// Writes the settings now. After a failed write they stay in RAM, and the server task writes them once they settle.
async fn write_now(settings: &mut crate::settings::SettingsStore) {
    if let Err(_e) = settings.persist().await {
        cnt!(bus_settings_write_errors: u32);
        error!("chorus: settings not written yet: {}", _e);
    }
}

/// The settings' bit rate of `rates`: classic CAN only, at one of the rates of [crate::can::bit_timing]. The node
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
