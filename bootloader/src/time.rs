//! The clock of the program: TIM2 counts microseconds, and `embassy_time` reads it.
//!
//! embassy-stm32's time driver is not used: nothing here waits in a task, so its alarms and its queue would only take
//! flash.

use core::cell::Cell;
use core::task::Waker;

use critical_section::Mutex;
use embassy_stm32::pac::{RCC, TIM2};
use embassy_time_driver::Driver;

/// TIM2 runs at the system clock ([`cannify_micro_board::clock::config`]): 64 MHz / 64.
const PRESCALER: u16 = 64 - 1;

/// The time that was read last. The counter wraps after 71 minutes, and the program reads the time all the time: a
/// counter below the last time's lower word has wrapped once.
struct Clock(Mutex<Cell<u64>>);

embassy_time_driver::time_driver_impl!(static CLOCK: Clock = Clock(Mutex::new(Cell::new(0))));

/// Starts the clock, after embassy's init.
pub(crate) fn start() {
    RCC.apbenr1().modify(|w| w.set_tim2en(true));
    // the first cycles after the clock is on do not reach the timer
    let _ = RCC.apbenr1().read();
    TIM2.psc().write_value(PRESCALER);
    // loads the prescaler
    TIM2.egr().write(|w| w.set_ug(true));
    TIM2.cr1().modify(|w| w.set_cen(true));
}

impl Driver for Clock {
    fn now(&self) -> u64 {
        critical_section::with(|cs| {
            let last = self.0.borrow(cs);
            let counter = TIM2.cnt().read();
            let mut high = (last.get() >> 32) as u32;
            if counter < last.get() as u32 {
                high = high.wrapping_add(1);
            }
            let now = u64::from(high) << 32 | u64::from(counter);
            last.set(now);
            now
        })
    }

    /// Nothing waits in a task. One that did would look at the time again and again.
    fn schedule_wake(&self, _at: u64, waker: &Waker) {
        waker.wake_by_ref();
    }
}
