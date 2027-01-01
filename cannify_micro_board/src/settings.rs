//! The settings record in flash: [`DeviceSettings`] in the `SETTINGS` region of `memory.x` (8K, the end of bank 2),
//! through `ww_settings`. The firmware writes it (`firmware/src/settings.rs`), the bootloader only reads the node id and
//! the bit rate in it.
//!
//! Adding a setting: a field with the next free `slot` and a `default`. A slot belongs to its field for good: a
//! removed field's slot goes into `#[settings(retired(..))]`, never to another field. Changing a default changes
//! the value of every device that never set the field. Field types: numbers, `bool`, `ArrayString` / `ArrayVec`,
//! enums and structs with `#[derive_shrink_wrap]` (an API type can be a setting as it is).
//! Rules and sizes: <https://github.com/vhrdtech/wire_weaver/blob/master/docs/api/settings.md>

use cannify_micro_api::{CanBitRate, CanIdPolicy};
use core::ops::Range;
use embassy_stm32::flash::FLASH_BASE;
use embedded_storage::nor_flash::NorFlash;
use ww_ecc_flash::EccSafeFlash;
use ww_settings::shrink_wrap::ArrayString;
use ww_settings::{Debounce, Key, Settings, Store};

/// The board's settings (key `Key::USER`: what users change).
#[derive(ww_settings::Settings, Clone, Debug, PartialEq)]
pub struct DeviceSettings {
    /// Name the user gives this unit, served as `label` (`ww_user_info::UserInfo`)
    #[setting(slot = 0, default = ArrayString::new())]
    pub label: ArrayString<32>,
    /// The LED after boot, served as `device.settings.led_at_boot`
    #[setting(slot = 1, default = false)]
    pub led_at_boot: bool,
    /// This board's node id on the CAN bus (1 to 63), served as `device.settings.can_node_id`; read at boot
    #[setting(slot = 2, default = crate::can::NODE_ID_DEFAULT)]
    pub can_node_id: u8,
    /// The CAN bus's bit rate, served as `device.settings.can_bit_rate`; read at boot
    #[setting(slot = 3, default = CanBitRate::Mbps1)]
    pub can_bit_rate: CanBitRate,
    /// The bus's allocator gave `can_node_id`, nobody set it
    #[setting(slot = 4, default = false)]
    pub can_node_id_allocated: bool,
    /// Whether the node id is fixed, served as `device.settings.can_id_policy`; read at boot
    #[setting(slot = 5, default = CanIdPolicy::ByOrigin)]
    pub can_id_policy: CanIdPolicy,
}

/// What the bootloader needs of [`DeviceSettings`]: the fields with these slots, as they are there.
#[cfg(feature = "blocking")]
#[derive(ww_settings::Settings, Clone, Debug, PartialEq)]
pub struct BusSettings {
    /// [`DeviceSettings::can_node_id`]
    #[setting(slot = 2, default = crate::can::NODE_ID_DEFAULT)]
    pub can_node_id: u8,
    /// [`DeviceSettings::can_bit_rate`]
    #[setting(slot = 3, default = CanBitRate::Mbps1)]
    pub can_bit_rate: CanBitRate,
}

/// The largest record.
const RECORD_LEN_MAX: usize = 64;
/// The store's buffer.
const STORE_BUF_LEN: usize = 256;

/// The store on the flash `F`. A word with an ECC error, left by a power cut, reads as zeros.
pub type SettingsFlash<F> = Store<EccSafeFlash<F>, STORE_BUF_LEN>;
/// The settings in RAM.
pub type BoardSettings = Settings<DeviceSettings, RECORD_LEN_MAX>;

unsafe extern "C" {
    // memory.x of both programs: offsets of SETTINGS from the start of the flash
    static __settings_start: u8;
    static __settings_end: u8;
}

/// The `SETTINGS` region of every layout, as offsets from the start of the flash: what a program that writes the
/// settings names as writable.
pub const FLASH_RANGE: Range<u32> = 0x7_E000..0x8_0000;

/// The `SETTINGS` region, as offsets from the start of the flash.
pub fn range() -> Range<u32> {
    (&raw const __settings_start) as u32..(&raw const __settings_end) as u32
}

/// The store in the `SETTINGS` region of `flash`, whose offsets start at the start of the flash. Nothing is read yet.
///
/// # Panics
///
/// When `SETTINGS` in memory.x is not [`FLASH_RANGE`], not page aligned, or shorter than 2 pages.
pub fn store<F: NorFlash>(flash: F) -> SettingsFlash<F> {
    assert!(range() == FLASH_RANGE, "SETTINGS in memory.x moved");
    // SAFETY: the offsets of `flash` start at FLASH_BASE, where the flash is mapped
    let flash = unsafe { EccSafeFlash::new(flash, FLASH_BASE as u32) };
    let Ok(store) = Store::new(flash, range()) else {
        panic!("SETTINGS in memory.x: page aligned, at least 2 pages");
    };
    store
}

/// The bus's settings in `flash`, for a program that only reads them. The flash is given back.
///
/// `None` when none are stored, or when this program can't read the record. The offsets of `flash` start at the start of
/// the flash.
#[cfg(feature = "blocking")]
pub fn read<F: NorFlash>(flash: F) -> (Option<BusSettings>, F) {
    // SAFETY: the offsets of `flash` start at FLASH_BASE, where the flash is mapped
    let mut flash = unsafe { EccSafeFlash::new(flash, FLASH_BASE as u32) };
    let read = ww_settings::reader::read::<_, RECORD_LEN_MAX, _>(&mut flash, range(), Key::USER);
    (read.ok().flatten(), flash.into_inner())
}

/// The settings at their defaults, before they are loaded from the [`store`].
pub fn defaults() -> BoardSettings {
    Settings::new(Key::USER, Debounce::default())
}
