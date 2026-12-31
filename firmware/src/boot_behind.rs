//! `mod boot` behind the CAN bootloader (cargo feature `bootloader`): the watchdog and the boot word it leaves to
//! the application, the reboots of `device.boot.reboot`, and the update node of `device.dfu.node`.
//!
//! `bedrock_rom_boot::early` and `after_init` are not used here: the bootloader counts the starts, and it takes the
//! request in the boot word as one for itself. The rules are in `cannify_micro_boot::app`, tested on a PC.
//!
//! - The bootloader started the independent watchdog, about 8 s, which cannot be stopped: [watch] feeds it.
//! - [watch] marks the start healthy once CAN or USB answers, or after a minute. Until then every start counts, and after three the
//!   bootloader stays.
//! - A reboot into the updater goes to the CAN bootloader over CAN, and to the STM32 ROM bootloader (USB DFU) over
//!   USB. The bootloader starts the application again before the ROM bootloader, so that request waits in RAM
//!   ([ROM_ORDER]).
//!
//! A flash through the ROM bootloader at 0x08000000 replaces the CAN bootloader.

use core::sync::atomic::{AtomicBool, Ordering};

use bedrock_rom_boot::Reboot;
use cannify_micro_boot::app::{
    Answers, Asked, DESCRIPTOR_ADDR, DESCRIPTOR_LEN, GEOMETRY_ID, Link, ROM_ORDER, ROM_ORDER_ADDR,
    STEADY_AFTER_SECS, Target, reboot_target, running_image,
};
use defmt::{info, unwrap};
use embassy_executor::Spawner;
use embassy_stm32::pac;
use ww_dfu::{
    BootTarget, GeometryId, ImageInfo, ImageVersion, NodeInfo, ProductId, SecurityCounter,
};

/// The boot was marked healthy.
static HEALTHY: AtomicBool = AtomicBool::new(false);

/// Nothing to tell: the bootloader decided this start.
pub struct Early;

/// First thing in main, before embassy's init: feeds the watchdog, and goes to the ROM bootloader when the run
/// before asked for it (never returns then).
pub fn early() -> Early {
    feed_watchdog();
    let order = ROM_ORDER_ADDR as *mut [u32; 2];
    // SAFETY: the last 16 bytes of RAM are in no region of memory-bootloader.x, and every bit pattern is a value
    let found = unsafe { order.read_volatile() };
    // SAFETY: as above
    unsafe { order.write_volatile([0; 2]) };
    if found == ROM_ORDER {
        // asked for over a link that works: not a failed start
        bedrock_rom_boot::mark_healthy();
        // SAFETY: the bootloader's reset left clocks, PLLs and NVIC as a reset does, and nothing but the watchdog
        // runs, which the ROM bootloader feeds (AN2606)
        unsafe { jump_to_rom() }
    }
    Early
}

/// # Safety
///
/// Only with clocks, PLLs and NVIC as a reset leaves them.
unsafe fn jump_to_rom() -> ! {
    let rom = bedrock_rom_boot::g0::ROM_BOOTLOADER;
    // SAFETY: the ROM's vector table; it sets up the rest
    unsafe {
        (*cortex_m::peripheral::SCB::PTR).vtor.write(rom);
        cortex_m::asm::bootload(rom as *const u32)
    }
}

/// Once RTT is up.
pub fn log(_early: &Early) {
    info!("boot: behind the CAN bootloader");
}

/// After embassy's init: the reboot task.
pub fn after_init(spawner: Spawner, _early: &Early) {
    spawner.spawn(unwrap!(reboot_task()));
}

/// Resets when `device.boot.reboot` asked for it, once its reply has left.
#[embassy_executor::task]
async fn reboot_task() {
    bedrock_rom_boot::reboot_when_asked().await
}

/// Call it from every turn of the server task, at least every few seconds: feeds the watchdog, and marks the boot
/// healthy once a link answers.
pub fn watch(usb_up: bool) {
    feed_watchdog();
    if HEALTHY.load(Ordering::Relaxed) {
        return;
    }
    let answers = Answers {
        // the host gave the board an address while it enumerated it
        usb: usb_up || pac::USB.daddr().read().add() != 0,
        // a transmission is over only once another node acknowledged the frame (RM0444, FDCAN_TXBTO)
        can: pac::FDCAN1.txbto().read().0 != 0,
        steady: embassy_time::Instant::now().as_secs() >= STEADY_AFTER_SECS,
    };
    if answers.proves_healthy() {
        bedrock_rom_boot::mark_healthy();
        HEALTHY.store(true, Ordering::Relaxed);
        info!(
            "boot: healthy (usb {}, can {}, a minute {})",
            answers.usb, answers.can, answers.steady
        );
    }
}

fn feed_watchdog() {
    pac::IWDG
        .kr()
        .write(|w| w.set_key(pac::iwdg::vals::Key::RESET));
}

/// `device.boot.reboot`, asked over the link `medium`. The reset follows `bedrock_rom_boot::REPLY_MS` later.
pub fn request(medium: crate::ww::Medium, into: BootTarget) {
    let link = match medium {
        crate::ww::Medium::Usb => Link::Usb,
        crate::ww::Medium::Can => Link::Can,
    };
    let asked = match into {
        BootTarget::App => Asked::App,
        BootTarget::Updater => Asked::Updater,
    };
    let into = match reboot_target(link, asked) {
        Target::App => Reboot::App,
        // the bootloader's name for its request is the ROM's: it stays and serves updates
        Target::CanBootloader => Reboot::Rom,
        Target::RomUsb => {
            // SAFETY: as in `early`
            unsafe { (ROM_ORDER_ADDR as *mut [u32; 2]).write_volatile(ROM_ORDER) };
            Reboot::App
        }
    };
    bedrock_rom_boot::request_reboot(into);
}

/// `device.dfu.node`: this program as the application of a one-slot board, with the version of its sealed image.
/// A program that was flashed without a descriptor has none.
pub fn node(product: &str) -> NodeInfo<'_> {
    // SAFETY: the last bytes of the slot, in mapped flash; the bootloader read all of it before this start
    let raw = unsafe { (DESCRIPTOR_ADDR as *const [u8; DESCRIPTOR_LEN]).read_volatile() };
    NodeInfo {
        geometry: GeometryId(GEOMETRY_ID),
        app: running_image(&raw).map(|image| ImageInfo {
            product: ProductId(image.product_id),
            version: ImageVersion(image.version),
            security_counter: SecurityCounter(image.security_counter),
        }),
        ..bedrock_rom_boot::dfu::node(product, false)
    }
}
