//! WireWeaver API of the cannify_micro firmware (`../cannify_micro_api`), served by `../firmware/src/ww.rs`.
//!
//! The crate name and version identify the API on the wire (`CANNIFY_MICRO_API_FULL_GID`), so bump the version with every
//! change and follow the WireWeaver evolution rules to stay compatible with deployed devices and hosts:
//! https://github.com/vhrdtech/wire_weaver/blob/master/docs/evolution/rules.md
//! Data types used in the API go here too, with `#[derive_shrink_wrap]`.
#![no_std]

use ww_api::prelude::*;

/// cannify_micro device
#[ww_api_root]
pub trait CannifyMicroApi {
    /// D14 solid on (`leds` shows it until another mode)
    #[effect(actuate)]
    fn led_on();
    /// D14 off (`leds` shows it until another mode)
    #[effect(actuate)]
    fn led_off();

    /// Device contract: firmware, last reset, board, ids, label, counters, log, variant, settings, boot, update node
    ww_impl!(device: Device);

    /// Raw access to the pins the board leaves free (docs/board/b129a_cannify-pins.md), for bring-up and pin tests
    /// (`ww pins tui`): one program at a time, every pin given back when it lets go or disconnects
    ww_impl!(pins: ww_pin_diag::PinDiag);

    /// D14 as one indication: global mode, brightness, identify. It breathes by default, in phase with other boards
    /// once `clock` is steered.
    ww_impl!(leds: ww_indication::Indication);
    /// Device clock: local time (U32 µs, wraps every 71.6 minutes), a host's steer points onto UTC (`host_sync`).
    /// No sync line.
    ww_impl!(clock: ww_timebase::Clock);
}

/// The device contract: what every WireWeaver device answers, so generic host tools (`ww info`, `ww log`) work.
#[ww_trait]
pub trait Device {
    /// Which firmware runs and its build id
    ww_impl!(firmware: ww_firmware_info::FirmwareInfo);
    /// Why the device last reset, with the crash record after a fault or panic, and the boot count
    ww_impl!(last_reset: ww_firmware_info::LastReset);
    /// Board name, revision and serial number
    ww_impl!(board: ww_board_info::BoardInfo);
    /// STM32 96-bit unique id
    ww_impl!(uid: ww_uid::Uid);
    /// Name the user gives this unit, kept in flash
    ww_impl!(label: ww_user_info::UserInfo);
    /// `cnt` counters: RAM and backup registers
    ww_impl!(counters: ww_counters::Counters);
    /// The defmt log, also kept while no host is connected
    ww_impl!(log: ww_log::LogDefmt);
    /// The chip on this board, read from the chip itself: device id, silicon revision, flash size
    property!(ro variant: Variant);
    /// Settings kept in flash
    ww_impl!(settings: Settings);
    /// Boot state, confirm, revert, reboot: `reboot(Updater)` goes to the STM32 ROM bootloader. The state is always
    /// `Confirmed` and there is no image to revert to, except in a firmware with two slots (`Profile::AB`).
    ww_impl!(boot: ww_dfu::BootControl);
    /// The update node: the firmware in place, written by a bootloader (`Profile::InPlace`, `device.boot` only), or
    /// two slots, and the firmware receives its update while it runs (`Profile::AB`)
    ww_impl!(dfu: Dfu);
}

/// Firmware update over the API (`ww_dfu`). A firmware with one slot only tells who the node is: its updates go through
/// the STM32 ROM bootloader (`device.boot.reboot(Updater)`, then `ww dfu stm32 flash`, USB DFU on PA11/PA12, the
/// board's own USB-C J3), or through the debug probe. One with two slots serves the group `update` as well.
#[ww_trait]
pub trait Dfu {
    /// Who this node is: product, profile, boot state, last result
    ww_impl!(node: ww_dfu::UpdateNode);
    /// The chunks in both slots, which a host compares with the new image
    #[since = "w1.3"]
    #[optional(update)]
    ww_impl!(inventory: ww_dfu::Inventory);
    /// The update into the slot that does not run, one step for each call
    #[since = "w1.3"]
    #[optional(update)]
    ww_impl!(stage: ww_dfu::Stage);
    /// The same update as one stream
    #[since = "w1.3"]
    #[optional(update)]
    ww_impl!(bulk: ww_dfu::StageBulk);
}

/// Settings kept in flash across power cycles. A write is in flash before the call answers. The label is
/// `device.label`, kept the same way.
#[ww_trait]
pub trait Settings {
    /// The LED after boot: on (`true`) or off, default off
    #[errors(CommonError(Fault))]
    #[effect(persist)]
    property!(rw led_at_boot: bool);
    /// Every setting back to its default, the label and the CAN settings too
    #[errors(CommonError(Fault))]
    #[effect(persist, destructive)]
    fn reset();
    /// This board's node id on the CAN bus, 1 to 63, default 16. The CAN link takes it at the next boot.
    /// An id written here is one a person set, see [`Settings::can_id_policy`].
    #[since = "w1.1"]
    #[errors(CommonError(Fault, InvalidArgument))]
    #[effect(persist)]
    property!(rw can_node_id: u8);
    /// The CAN bus's bit rate, classic frames, default 1 Mbit/s. The CAN link takes it at the next boot.
    #[since = "w1.1"]
    #[errors(CommonError(Fault))]
    #[effect(persist)]
    property!(rw can_bit_rate: CanBitRate);
    /// Whether the board keeps its node id when another board on the bus has it too, by who gave the id by default.
    /// The CAN link takes it at the next boot.
    #[since = "w1.2"]
    #[errors(CommonError(Fault, InvalidArgument))]
    #[effect(persist)]
    property!(rw can_id_policy: CanIdPolicy);
}

/// What the board does when another board on the bus has its node id, see [`Settings::can_id_policy`]. With a fixed id
/// it falls silent and D14 blinks fast, until a person gives one of the two another id. With one that may move it
/// asks the bus's allocator for a new id.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Copy, Clone, Debug, PartialEq, Eq), ww_repr = unib32, future_version = Newer)]
pub enum CanIdPolicy {
    /// By who gave the id: one a person set, or the default one, is fixed; one the allocator gave may move
    ByOrigin,
    /// Fixed, also when the allocator gave it
    Fixed,
    /// May move, also when a person set it
    Movable,
}

/// The nominal bit rate of the CAN bus, see [`Settings::can_bit_rate`]. Each one is an exact bit time from the 12 MHz
/// crystal, sampled at 83 %. A rate added later is a compatible change: an older host reads it as
/// [`Newer`](CanBitRate::Newer).
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Copy, Clone, Debug, PartialEq, Eq), ww_repr = unib32, future_version = Newer)]
pub enum CanBitRate {
    /// 125 kbit/s
    Kbps125,
    /// 250 kbit/s
    Kbps250,
    /// 500 kbit/s
    Kbps500,
    /// 1 Mbit/s
    Mbps1,
}

/// The chip a board carries, see [`Device::variant`]: every B129A has an STM32G0B1CET6 (LQFP48), what can differ is its
/// silicon revision.
#[derive_shrink_wrap(
    borrowed,
    owned(feature = "std"),
    derive(Copy, Clone, Debug, PartialEq, Eq)
)]
pub struct Variant {
    /// DBGMCU_IDCODE.DEV_ID: 0x467 for STM32G0B1 / G0C1
    pub dev_id: u16,
    /// DBGMCU_IDCODE.REV_ID, the raw silicon revision code
    pub rev_id: u16,
    /// The silicon revision `rev_id` stands for (ES0548)
    pub revision: SiliconRevision,
    /// Flash size in KiB (FLASH_SIZE register): 512 on the G0B1CE
    pub flash_kib: u16,
}

/// Silicon revision of an STM32G0B1 / G0C1 as ES0548 lists them, see [`Variant::rev_id`] for the raw code. The
/// revisions keep the sheet's order and a new one is only ever added at the end, so a firmware that knows it is a
/// compatible API change: an older host reads it as [`Newer`](SiliconRevision::Newer), with the code in `rev_id`.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Copy, Clone, Debug, PartialEq, Eq), ww_repr = unib32, future_version = Newer)]
pub enum SiliconRevision {
    /// A REV_ID this firmware doesn't know (a revision newer than it), the code is in `rev_id`
    Unknown,
    /// Revision A, REV_ID 0x1000
    A,
    /// Revision Z, REV_ID 0x1001, marked Z or 3
    Z,
    /// Revision Y, REV_ID 0x1003, marked Y or 4
    Y,
}

impl SiliconRevision {
    /// The revision of a DBGMCU_IDCODE.REV_ID value.
    pub const fn from_rev_id(rev_id: u16) -> Self {
        match rev_id {
            0x1000 => SiliconRevision::A,
            0x1001 => SiliconRevision::Z,
            0x1003 => SiliconRevision::Y,
            _ => SiliconRevision::Unknown,
        }
    }
}
