//! Settings kept in flash: `DeviceSettings` in the `SETTINGS` region of `memory.x` (8K, the end of bank 2), through
//! `ww_settings`: a record of the fields that differ from their default, power-cut safe at any point of a write or an
//! erase, readable by older and newer firmware.
//!
//! The record is `cannify_micro_board::settings`, which the bootloader reads as well: add a setting there.
//!
//! Written when it settles: [SettingsStore::set] changes RAM, the record is written 1 s after the last change (10 s
//! at most), by whoever calls [SettingsStore::persist_if_due] (the server task in ww.rs). Where an `Ok` must mean
//! "survives a power cut", call [SettingsStore::persist] before answering (the `label` handler in ww.rs).
//!
//! The flash has ECC: a word whose write a power cut interrupted raises an NMI when read. `EccSafeFlash` reads it
//! as zeros instead (the store skips it like any cut write), with `ww_ecc_flash::on_nmi()` in the NMI handler
//! (main.rs). Without it such a word would fault on every boot.
//!
//! Code running from bank 1 keeps running while bank 2 erases; code placed in bank 2 (an image above half the
//! flash) stalls like on a single-bank part.

use cannify_micro_board::flash::FlashError as ChipError;
#[cfg(not(feature = "swap"))]
use cannify_micro_board::flash::{ChipFlash, Writable};
use cannify_micro_board::settings::{self, BoardSettings, DeviceSettings};
use defmt::{error, info};
use embassy_time::Instant;
use ww_settings::Persisted;

/// The flash, with nothing but the settings writable
#[cfg(not(feature = "swap"))]
type Flash = ChipFlash<SettingsOnly>;
/// The flash, shared with the slots of the update (src/update.rs)
#[cfg(feature = "swap")]
type Flash = crate::update::SharedFlash;

/// What this firmware may erase and write
#[cfg(not(feature = "swap"))]
pub struct SettingsOnly;

#[cfg(not(feature = "swap"))]
impl Writable for SettingsOnly {
    const RANGES: &'static [core::ops::Range<u32>] = &[settings::FLASH_RANGE];
}

type FlashError = ww_ecc_flash::Error<ChipError>;
/// What can go wrong when writing the settings
pub type Error = ww_settings::Error<FlashError>;

/// [DeviceSettings] in RAM, and the flash store they are written to.
pub struct SettingsStore {
    store: settings::SettingsFlash<Flash>,
    settings: BoardSettings,
    /// After a failed write: no new try before this
    retry_at: Instant,
}

/// Wait after a failed write before [SettingsStore::persist_if_due] tries again
const RETRY_MS: u64 = 10_000;

impl SettingsStore {
    /// Reads the settings from flash; any field not stored is at its default. Never writes the flash.
    pub async fn load(flash: Flash) -> Self {
        let mut this = SettingsStore {
            store: settings::store(flash),
            settings: settings::defaults(),
            retry_at: Instant::MIN,
        };
        match this.settings.load(&mut this.store).await {
            Ok(report) => info!("settings: {}", report),
            Err(e) => error!("settings not read, defaults: {}", e),
        }
        this
    }

    pub fn get(&self) -> &DeviceSettings {
        self.settings.get()
    }

    /// Changes the settings in RAM; written by [Self::persist_if_due] once they settle. `false`: nothing changed.
    pub fn set(&mut self, f: impl FnOnce(&mut DeviceSettings)) -> bool {
        self.settings.set(now_ms(), f)
    }

    /// Every setting back to its default in RAM; written by [Self::persist_if_due] once they settle, or by
    /// [Self::persist].
    pub fn reset_to_defaults(&mut self) {
        self.settings.reset_to_defaults(now_ms());
    }

    /// Writes the settings now (if they differ from what is stored): `Ok` means they survive a power cut.
    pub async fn persist(&mut self) -> Result<(), Error> {
        if let Persisted::Written(_) = self.settings.persist(&mut self.store).await? {
            self.erase_ahead().await;
        }
        Ok(())
    }

    /// When [Self::persist_if_due] has something to write, `Instant::MAX` when nothing changed.
    pub fn due_at(&self) -> Instant {
        self.settings.due_at().map_or(Instant::MAX, |at| {
            Instant::from_millis(at).max(self.retry_at)
        })
    }

    /// Writes the settings if they changed and settled ([Self::due_at]).
    pub async fn persist_if_due(&mut self) {
        if Instant::now() < self.retry_at {
            return;
        }
        match self
            .settings
            .persist_if_due(&mut self.store, now_ms())
            .await
        {
            Ok(Some(Persisted::Written(_))) => self.erase_ahead().await,
            Ok(_) => {}
            Err(_e) => {
                // kept in RAM, tried again in RETRY_MS
                self.retry_at = Instant::now() + embassy_time::Duration::from_millis(RETRY_MS);
                error!("settings not written: {}", _e);
            }
        }
    }

    /// Erases the page the next compaction moves to, if it needs it, so a later write doesn't erase.
    async fn erase_ahead(&mut self) {
        if let Err(e) = self.store.maintain().await {
            error!("settings erase ahead failed: {}", e);
        }
    }
}

fn now_ms() -> u64 {
    Instant::now().as_millis()
}
