#![no_std]
#![no_main]

// behind the CAN bootloader, `boot` is another module with the same three calls
#[cfg_attr(feature = "bootloader", path = "boot_behind.rs")]
mod boot;
mod can;
mod chorus;
mod last_reset;
mod led;
mod log;
mod pins;
mod reboot;
mod settings;
mod sync;
mod ww;

use cnt::cnt; // cnt::bkp_cnt! for counters in backup registers
use defmt::{error, info, unwrap};

use cannify_micro_board::can::CanPins;
use cannify_micro_board::clock;
use cortex_m_rt::exception;
use embassy_stm32::rcc::{Hsi48Config, mux};
use embassy_time::Timer;

#[embassy_executor::main]
async fn main(spawner: embassy_executor::Spawner) {
    // First: may reset once (after the ROM bootloader's jump) or jump into the ROM bootloader (src/boot.rs); behind
    // the CAN bootloader, src/boot_behind.rs
    let early = boot::early();
    // RTT channel: the log's tee (src/log.rs)
    log::init_rtt();
    info!("cannify_micro starting...");
    boot::log(&early);
    let last_reset = last_reset::boot(); // reset cause and crash record (src/last_reset.rs), logged
    // the clock tree, shared with the bootloader: 64 MHz from the crystal, 40 MHz for the FDCAN
    let mut config = clock::config();
    // USB clock: HSI48, trimmed by CRS from USB start-of-frame packets
    config.rcc.hsi48 = Some(Hsi48Config {
        sync_from_usb: true,
    });
    config.rcc.mux.usbsel = mux::Usbsel::HSI48;
    let p = embassy_stm32::init(config);
    clock::enable_prefetch();
    clock::enable_backup_registers(); // for cnt's backup counters and the boot word
    boot::after_init(spawner, &early); // the boot word again, the rescue after a boot loop, the reboot task

    let flash = cannify_micro_board::flash::ChipFlash::new(p.FLASH);
    let settings = settings::SettingsStore::load(flash).await;
    info!("label: {}", settings.get().label);

    // D14 breathes, or shines solid with led_at_boot (src/led.rs)
    let led_mode = if settings.get().led_at_boot {
        led::Mode::On
    } else {
        led::DEFAULT_MODE
    };
    spawner.spawn(unwrap!(led::led_task(p.TIM15, p.PB14, led_mode)));
    // every free pin, for `pins` (src/pins.rs): take a pin out of its list there to use it here
    let pins = pins::Pins::new(pins::take!(p));

    let state = ww::ServerState::new(last_reset, settings, pins, led_mode).await;
    let driver = ww::usb_driver(p.USB, p.PA12, p.PA11);
    let can = can::CanPeripherals {
        pins: CanPins {
            tx: p.PD1,
            rx: p.PB8,
            standby: p.PC13,
        },
        tim3: p.TIM3,
    };
    ww::start(spawner, driver, can, state);

    info!("init done");
    loop {
        cnt!(loop_iterations: u32);
        Timer::after_millis(1000).await;
    }
}

#[exception]
unsafe fn DefaultHandler(irqn: i16) {
    cnt!(unhandled_exceptions: u32, warn);
    cnt::bkp_cnt!(unhandled_exceptions_total: u32, warn);
    error!("unhandled exception, IRQn = {}", irqn);
}

#[exception]
unsafe fn NonMaskableInt() {
    // a flash word with an ECC error, read by the settings store (a power cut while it was written): it reads as
    // zeros, the store skips it
    if ww_ecc_flash::on_nmi() {
        return;
    }
    panic!("NMI: not a flash ECC error of a settings read");
}

#[exception]
unsafe fn HardFault(ef: &cortex_m_rt::ExceptionFrame) -> ! {
    let exc_return = bedrock_crash::exc_return!(); // first: lr still holds EXC_RETURN here
    // Saved for the next boot (src/last_reset.rs, served as LastReset). With `probe-rs run` the debugger
    // stops at the fault before this handler runs.
    unsafe { bedrock_crash::capture_fault(ef, exc_return, last_reset::uptime_ms()) };
    cnt::bkp_cnt!(hard_faults: u32, error);
    error!(
        "HardFault pc={=u32:#010x} lr={=u32:#010x} xpsr={=u32:#010x} r0={=u32:#x} r1={=u32:#x} r2={=u32:#x} r3={=u32:#x} r12={=u32:#x}",
        ef.pc(),
        ef.lr(),
        ef.xpsr(),
        ef.r0(),
        ef.r1(),
        ef.r2(),
        ef.r3(),
        ef.r12()
    );
    bedrock_crash::reset()
}
