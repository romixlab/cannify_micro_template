//! The critical section of the program, as `cortex-m` has it for one core, but out of line: a call is shorter than the
//! code, which the compiler would put into every place that uses it.

use critical_section::RawRestoreState;

struct SingleCore;
critical_section::set_impl!(SingleCore);

// SAFETY: with interrupts masked nothing else runs on a chip with one core, and the barriers of `cortex_m` keep the
// accesses inside
unsafe impl critical_section::Impl for SingleCore {
    #[inline(never)]
    unsafe fn acquire() -> RawRestoreState {
        let was_active = cortex_m::register::primask::read().is_active();
        cortex_m::interrupt::disable();
        was_active
    }

    #[inline(never)]
    unsafe fn release(was_active: RawRestoreState) {
        if was_active {
            // SAFETY: interrupts were on before this critical section
            unsafe { cortex_m::interrupt::enable() }
        }
    }
}
