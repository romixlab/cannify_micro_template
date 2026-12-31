//! The independent watchdog, about 8 s: it resets a program that hangs, this one as well as the application.
//!
//! It cannot be stopped, so an application has to feed it from its start on.

use embassy_stm32::pac::IWDG;
use embassy_stm32::pac::iwdg::vals::{Key, Pr};

/// Looks at the status register, enough for the few cycles of the 32 kHz clock that a register update takes.
const UPDATE_POLLS_MAX: u32 = 100_000;

/// Starts the watchdog: 4096 steps of 32 kHz / 64, 8.2 s.
pub(crate) fn start() {
    IWDG.kr().write(|w| w.set_key(Key::START));
    IWDG.kr().write(|w| w.set_key(Key::ENABLE));
    IWDG.pr().write(|w| w.set_pr(Pr::DIVIDE_BY64));
    IWDG.rlr().write(|w| w.set_rl(0xFFF));
    // RM0444 "Configuring the IWDG when the window option is disabled": wait for the update, then refresh
    for _ in 0..UPDATE_POLLS_MAX {
        let status = IWDG.sr().read();
        if !status.pvu() && !status.rvu() {
            break;
        }
    }
    feed();
}

/// Gives the program another 8 s.
pub(crate) fn feed() {
    IWDG.kr().write(|w| w.set_key(Key::RESET));
}
