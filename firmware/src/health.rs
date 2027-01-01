//! Whether this start of the firmware is healthy, behind either bootloader (cargo features `bootloader` and `swap`):
//! a link answers, or it ran for a minute. The rule is `cannify_micro_boot::app::Answers`, tested on a PC.

use core::sync::atomic::{AtomicBool, Ordering};

use cannify_micro_boot::app::{Answers, STEADY_AFTER_SECS};
use defmt::info;
use embassy_stm32::pac;

/// The boot was marked healthy.
static HEALTHY: AtomicBool = AtomicBool::new(false);

/// Call it from every turn of the server task, at least every few seconds: feeds the watchdog, and marks the boot
/// healthy once a link answers. Returns whether the boot is healthy.
pub fn watch(usb_up: bool) -> bool {
    feed_watchdog();
    if HEALTHY.load(Ordering::Relaxed) {
        return true;
    }
    let answers = Answers {
        // the host gave the board an address while it enumerated it
        usb: usb_up || pac::USB.daddr().read().add() != 0,
        // a transmission is over only once another node acknowledged the frame (RM0444, FDCAN_TXBTO)
        can: pac::FDCAN1.txbto().read().0 != 0,
        steady: embassy_time::Instant::now().as_secs() >= STEADY_AFTER_SECS,
    };
    if !answers.proves_healthy() {
        return false;
    }
    bedrock_rom_boot::mark_healthy();
    HEALTHY.store(true, Ordering::Relaxed);
    info!(
        "boot: healthy (usb {}, can {}, a minute {})",
        answers.usb, answers.can, answers.steady
    );
    true
}

/// Gives the program another 8 s before the independent watchdog, which the bootloader started, resets the chip.
pub fn feed_watchdog() {
    cannify_micro_board::watchdog::feed();
}
