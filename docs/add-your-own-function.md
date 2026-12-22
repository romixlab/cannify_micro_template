# Add your own function to the bus

On a CAN bus, a host often wants several boards to do the same thing at once: switch on every LED, stop every motor,
or read every temperature. WireWeaver's Chorus layer does this with one request, sent to a group of boards or to every
board, which each board answers with its own handlers. This page shows how the template does it and how you add a
function of your own.

Each board also keeps its point-to-point API over CAN, the same API it serves over USB. Chorus requests travel beside
those requests on the same bus. WireWeaver's [Chorus guide](https://github.com/vhrdtech/wire_weaver/blob/master/docs/api/chorus.md)
explains the messages in full.

## How a bus request reaches a handler

A bus request doesn't name a path in one board's API, because boards on one bus can run different firmware. Instead,
it names a role: a trait with an id in WireWeaver's `ww_global` ledger. Each board looks the role up in its own API and
runs the handler it already has for that item. For example, a write of `mode` to the role
`ww_indication::Indication` runs the same `set_leds_mode` handler as a write of `leds.mode` over USB.

The bus API lists what the boards of one bus share: the roles, the groups of boards, and the sync points. A group is a
set of boards that one request reaches, and each group has one role. In this template, the bus API is the crate
`cannify_micro_bus_api`:

```rust
#[chorus_bus]
#[effect(actuate)]
pub trait CannifyMicroBus {
    ww_impl!(leds: Indication);
    group!(lamps: Indication, members = 8);
}
```

Every board is in the group `lamps`, so a host that writes `mode` to `lamps` sets the LED (D14) on every board of
the bus.

## Where the template does it

The bus touches four places in the firmware. Each one is short:

| Place | What it does |
|---|---|
| `cannify_micro_bus_api/src/lib.rs` | The bus API: its roles and its groups. |
| `firmware/src/ww.rs`, `ww_codegen!` | `chorus = cannify_micro_bus_api::CannifyMicroBus` builds the table that finds each role in the board's API. |
| `firmware/src/chorus.rs` | The node: the groups the board is in, its rank in each, and its part in discovery. |
| `firmware/src/can.rs` | The CAN server, which serves the point-to-point requests and the bus requests. |

A rank is a board's place in a group, from 0. It matters only to a request that writes a different value to each
member of a group (`WriteEach`), which gives rank `r` the value at position `r`. The template puts every board at
rank 0, so all of them take the same value. If you use `WriteEach`, give each board its own rank, for example from a
setting.

## Adding a role

A role is a trait that the boards serve and the bus API names. To add one, follow these steps:

1. Write the function as a trait with `#[ww_trait]`, or pick a trait of WireWeaver's standard library that already
   does it.
2. Serve the trait in the device's API: add `ww_impl!(name: YourTrait)` to `CannifyMicroApi` in
   `cannify_micro_api/src/lib.rs`, and write its handlers in `firmware/src/ww/`. The compiler lists the handlers
   that are missing.
3. Add the role to the bus API: `ww_impl!(name: YourTrait)` in `CannifyMicroBus`, and a `group!` for the boards
   that a request reaches together. Add groups at the end only, because a group's id is its position.
4. Bump the version of each API crate you changed (`cannify_micro_api`, `cannify_micro_bus_api`), then run
   `just api-save`.
5. Put the board in the new group in `firmware/src/chorus.rs`: one more `.in_group(...)` on `NODE` and one more
   entry in `MEMBERSHIPS`, with the board's rank.
6. Build the firmware with `just lint` and try the request from a host.

A role needs an id in the `ww_global` ledger, because that id is how a request names it. The traits of WireWeaver's
standard library have one, such as `ww_indication::Indication` (25) and `ww_timebase::Clock` (24). A trait of your own
project has none yet. WireWeaver's feature SRV-103 adds blocks of ids that a project assigns to its own traits. Until
then, the bus API refuses to build with a role that has no id, and it names the trait.

For example, the board already serves `clock: ww_timebase::Clock`. To read the clock state of every board with one
request, add `ww_impl!(clock: Clock)` to `CannifyMicroBus` (steps 3 and 4). The board needs no new handler, since
`Clock` is already in its API.

## Node ids and discovery

Every board on the bus has a node id from 1 to 63. The template's board is node 16 by default, and
`cannify settings can-node-id` changes it. Two boards on one bus need different node ids.

Each board also takes part in discovery, which WireWeaver's
[CAN transport guide](https://github.com/vhrdtech/wire_weaver/blob/master/docs/transport/can.md#discovery)
describes:

- It sends a heartbeat to every node once a second, so a host knows which boards are on the bus.
- It answers a roll call with its unique id, its firmware version, and its API.
- It takes a new node id or a new bit rate that a host sends to its unique id, and keeps it in the settings.
- It notices when another board has its node id.

A new node id or bit rate from discovery takes effect at once.

### Two boards with one node id

A node id is fixed or movable, by who gave it. An id that a person set is fixed, and so is the default one. An id that
the bus's allocator gave may move. `cannify settings can-id-policy fixed` or `movable` overrides this for the board
from the next boot, and `by-origin` goes back to the default.

Before a board uses a fixed id, it listens for about 1.5 seconds. If another board has the id, the board falls silent
and D14 blinks fast. It stays silent until a person gives it another id: `cannify settings can-node-id` over USB and a
reboot, or a host that calls `set_node_id` with the board's unique id over CAN. A board with a movable id asks the
allocator for a new one instead.

### The bit rate of the whole bus

A host asks every board first whether it can run at the new bit rate. If one refuses, nothing changes. The boards run
at 125, 250, 500 and 1000 kbit/s with classic frames and refuse any other bit rate, so a switch to 800 kbit/s shows a
refusal.

At the shared time the host chose, every board takes the new bit rate on trial. The settings keep it only once the host
has found every board there. Without that, each board returns to the old bit rate after 4 seconds.
