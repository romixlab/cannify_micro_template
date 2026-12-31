//! Checks `bootloader/src/builtins.rs` on an emulated Cortex-M0, and counts the instructions of a SHA-256.
//!
//! `just test-bootloader` runs it. A failed check panics and ends QEMU with an error.

#![no_std]
#![no_main]

#[path = "../../src/builtins.rs"]
mod builtins;

use core::ffi::c_void;
use core::hint::black_box;
use core::panic::PanicInfo;

use cortex_m::peripheral::SYST;
use cortex_m::peripheral::syst::SystClkSource;
use cortex_m_rt::entry;
use cortex_m_semihosting::debug::{self, EXIT_FAILURE, EXIT_SUCCESS};
use cortex_m_semihosting::hprintln;
use sha2::{Digest, Sha256};

unsafe extern "C" {
    fn memcpy(to: *mut c_void, from: *const c_void, len: usize) -> *mut c_void;
    fn memmove(to: *mut c_void, from: *const c_void, len: usize) -> *mut c_void;
    fn memset(to: *mut c_void, byte: i32, len: usize) -> *mut c_void;
    fn __aeabi_memset(to: *mut u8, len: usize, byte: i32);
    fn __aeabi_memclr(to: *mut u8, len: usize);
    /// The quotient in the low word, the rest in the high one: r0 and r1.
    fn __aeabi_uidivmod(number: u32, by: u32) -> u64;
}

const LEN: usize = 48;

/// A buffer at the start of a word, so that an offset is an alignment.
#[repr(align(4))]
#[derive(Clone, Copy, PartialEq)]
struct Words([u8; LEN]);

impl Words {
    fn numbered() -> Self {
        let mut words = Self([0; LEN]);
        for (n, byte) in words.0.iter_mut().enumerate() {
            *byte = n as u8 + 1;
        }
        words
    }
}

/// Every alignment and every length to 20, inside one buffer, so that the two ranges overlap in both directions.
fn check_moves() {
    for from in 0..12 {
        for to in 0..12 {
            for len in 0..=20 {
                let source = Words::numbered();
                let mut expected = source;
                for n in 0..len {
                    // `black_box`: the compiler must not make a call of memcpy from the loop
                    expected.0[to + n] = *black_box(&source.0[from + n]);
                }
                let mut got = source;
                let base = got.0.as_mut_ptr();
                // SAFETY: both ranges end below 32, inside the buffer, and memmove takes ranges that overlap
                let end = unsafe { memmove(base.add(to).cast(), base.add(from).cast(), len) };
                assert!(
                    end.cast() == base.wrapping_add(to),
                    "memmove returns its first argument"
                );
                assert!(got == expected, "memmove {from} to {to}, {len} bytes");

                let mut copied = Words([0; LEN]);
                let mut expected = Words([0; LEN]);
                for n in 0..len {
                    expected.0[to + n] = *black_box(&source.0[from + n]);
                }
                // SAFETY: two buffers, and both ranges end inside them
                unsafe {
                    memcpy(
                        copied.0.as_mut_ptr().add(to).cast(),
                        source.0.as_ptr().add(from).cast(),
                        len,
                    )
                };
                assert!(copied == expected, "memcpy {from} to {to}, {len} bytes");
            }
        }
    }
}

fn check_fills() {
    for to in 0..8 {
        for len in 0..=20 {
            for byte in [0x00, 0x5a, 0xff] {
                let mut expected = Words::numbered();
                for n in 0..len {
                    expected.0[to + n] = *black_box(&byte);
                }
                let [mut c, mut arm, mut clear] = [Words::numbered(); 3];
                // SAFETY: the ranges end below 32, inside the buffers. The bits above a byte must not matter
                unsafe {
                    let start = c.0.as_mut_ptr().add(to).cast();
                    assert!(
                        memset(start, i32::from(byte) | 0x1200, len) == start,
                        "memset returns its first argument"
                    );
                    __aeabi_memset(arm.0.as_mut_ptr().add(to), len, i32::from(byte) | 0x1200);
                    __aeabi_memclr(clear.0.as_mut_ptr().add(to), len);
                }
                assert!(c == expected, "memset at {to}, {len} bytes");
                assert!(arm == expected, "__aeabi_memset at {to}, {len} bytes");
                if byte == 0 {
                    assert!(clear == expected, "__aeabi_memclr at {to}, {len} bytes");
                }
            }
        }
    }
}

fn check_divisions() {
    const EDGES: [u32; 14] = [
        1,
        2,
        3,
        7,
        10,
        64,
        1000,
        0xffff,
        0x1_0000,
        0x7fff_ffff,
        0x8000_0000,
        0x8000_0001,
        0xffff_fffe,
        0xffff_ffff,
    ];
    let check = |number: u32, by: u32| {
        // SAFETY: a division of two numbers, `by` is not 0
        let result = unsafe { __aeabi_uidivmod(number, by) };
        let (quotient, rest) = (result as u32, (result >> 32) as u32);
        assert!(rest < by, "{number} / {by}: rest {rest}");
        let back = u64::from(quotient) * u64::from(by) + u64::from(rest);
        assert!(
            back == u64::from(number),
            "{number} / {by}: {quotient}, rest {rest}"
        );
    };
    for by in EDGES {
        check(0, by);
        for number in EDGES {
            check(number, by);
        }
    }
    let mut random = 0x9e37_79b9_u32;
    let mut next = || {
        random ^= random << 13;
        random ^= random >> 17;
        random ^= random << 5;
        random
    };
    for _ in 0..2000 {
        let (number, by) = (next(), next() >> (next() % 32));
        check(number, by.max(1));
    }
}

/// Instructions that `run` takes: QEMU gives each one 1 ns, and SysTick counts at 16 MHz.
fn instructions(syst: &mut SYST, run: impl FnOnce()) -> u32 {
    syst.set_clock_source(SystClkSource::Core);
    syst.set_reload(0x00ff_ffff);
    syst.clear_current();
    syst.enable_counter();
    let start = SYST::get_current();
    run();
    let ticks = start.wrapping_sub(SYST::get_current()) & 0x00ff_ffff;
    // 62.5 ns a tick
    ticks * 125 / 2
}

#[entry]
fn main() -> ! {
    check_moves();
    check_fills();
    check_divisions();
    hprintln!("builtins: ok");

    // as the check of the slot reads it: 2 KB at a time
    static CHUNK: [u8; 2048] = [0xa5; 2048];
    let mut core = cortex_m::Peripherals::take().expect("taken once");
    let count = instructions(&mut core.SYST, || {
        let mut sha = Sha256::new();
        for _ in 0..8 {
            sha.update(black_box(&CHUNK));
        }
        black_box(sha.finalize());
    });
    hprintln!("sha-256: {} instructions for 1 KB", count / 16);
    debug::exit(EXIT_SUCCESS);
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    hprintln!("{}", info);
    debug::exit(EXIT_FAILURE);
    loop {}
}
