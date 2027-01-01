//! The reboots a host asks for (`device.boot.reboot`): the reply leaves, every session is closed, then the chip
//! resets.
//!
//! A host that gets no `Disconnect` keeps its session until the link counts as dead, about 7 s, and only then
//! connects again. [server_task](crate::ww) owns both links and closes them when [closing] says so; the reset follows
//! in any case, also when a link hangs.

use bedrock_rom_boot::{REPLY_MS, Reboot};
use defmt::{info, warn};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Timer, with_timeout};

/// Where the reboot asked for goes.
static ASKED: Signal<CriticalSectionRawMutex, Reboot> = Signal::new();
/// The reply has left: the server closes its sessions.
static CLOSE: Signal<CriticalSectionRawMutex, ()> = Signal::new();
/// The server closed its sessions.
static CLOSED: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// The longest wait for the server to close its sessions: more than the send timeouts of USB (250 ms) and CAN
/// (100 ms) together.
const CLOSE_MAX: Duration = Duration::from_millis(500);
/// Time for the last frames to leave the USB and CAN peripherals.
const LAST_FRAMES: Duration = Duration::from_millis(20);

/// Resets into `into` once the reply to this request has left and the sessions are closed.
pub fn request(into: Reboot) {
    ASKED.signal(into);
}

/// Waits until the server has to close its sessions. Cancel-safe.
pub async fn closing() {
    CLOSE.wait().await;
}

/// The server closed its sessions and serves nobody anymore.
pub fn closed() {
    CLOSED.signal(());
}

/// Resets when a host asked for it.
#[embassy_executor::task]
pub async fn reboot_task() {
    let into = ASKED.wait().await;
    Timer::after_millis(REPLY_MS).await;
    CLOSE.signal(());
    match with_timeout(CLOSE_MAX, CLOSED.wait()).await {
        Ok(()) => info!("reboot: sessions closed"),
        Err(_) => warn!("reboot: a link hangs, its session stays open"),
    }
    Timer::after(LAST_FRAMES).await;
    bedrock_rom_boot::reboot(into)
}
