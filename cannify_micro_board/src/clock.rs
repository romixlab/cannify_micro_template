//! The clock tree, the flash prefetch and the backup registers.

use embassy_stm32::Config;
use embassy_stm32::pac;
use embassy_stm32::rcc::{
    Hse, HseMode, Pll, PllMul, PllPreDiv, PllQDiv, PllRDiv, PllSource, Sysclk, mux,
};
use embassy_stm32::time::Hertz;

/// The clock tree both programs run at, without a USB clock.
///
/// The 12 MHz crystal Y2 (HSE) feeds the PLL: 12 MHz / 3 * 80 = 320 MHz VCO, R divider 5 = 64 MHz system clock, the
/// chip's maximum. AHB and APB run at 64 MHz too (embassy's default prescalers). The FDCAN kernel clock is the PLL's Q
/// output, 320 MHz / 8 = 40 MHz: exact bit times for the usual rates, 5 and 8 Mbit/s of CAN FD among them.
pub fn config() -> Config {
    let mut config = Config::default();
    config.rcc.hse = Some(Hse {
        freq: Hertz::mhz(12),
        mode: HseMode::Oscillator,
    });
    config.rcc.pll = Some(Pll {
        source: PllSource::HSE,
        prediv: PllPreDiv::DIV3,
        mul: PllMul::MUL80,
        divp: None,
        divq: Some(PllQDiv::DIV8),
        divr: Some(PllRDiv::DIV5),
    });
    config.rcc.sys = Sysclk::PLL1_R;
    config.rcc.mux.fdcansel = mux::Fdcansel::PLL1_Q;
    config
}

/// Turns the flash prefetch on, after embassy's init.
///
/// embassy-stm32 0.6 sets the flash wait states on the G0 but leaves PRFTEN off, so sequential fetches stall with wait
/// states (8-16% slower code at 64 MHz); embassy main turns it on itself (#7276). ES0548 2.2.10: on this dual-bank part
/// prefetch can fail on a branch into the other flash bank, so all code of both programs has to stay in bank 1 (each
/// memory.x stops the link otherwise); clear PRFTEN instead when the code outgrows it.
pub fn enable_prefetch() {
    pac::FLASH.acr().modify(|w| w.set_prften(true));
}

/// Enables write access to the TAMP backup registers.
///
/// They are only accessible with DBP set and (on most families) the RTC APB clock enabled. A backup domain reset clears
/// them, so do not call `reset_backup_domain()`.
pub fn enable_backup_registers() {
    let rcc = pac::RCC;
    rcc.apbenr1().modify(|w| w.set_pwren(true));
    let _ = rcc.apbenr1().read(); // make sure the enable went through
    pac::PWR.cr1().modify(|w| w.set_dbp(true));
    rcc.apbenr1().modify(|w| w.set_rtcapben(true));
}
