//! The rules of the application behind the bootloader.

use cannify_micro_boot::app::{
    APP_CODE_END, APP_START, Answers, Asked, DESCRIPTOR_ADDR, DESCRIPTOR_LEN, GEOMETRY_ID, Link,
    ROM_ORDER_ADDR, SLOT_LEN, Target, reboot_target, running_image,
};
use cannify_micro_boot::{
    BootWord, Call, Decision, Image, PRODUCT_ID, Reason, Reboot, decide, word_after,
};
use chunky::chips::STM32G0B1CE_IN_PLACE;
use chunky_server::{ImageMeta, Signer, build_image};

/// The linker script of the firmware behind the bootloader.
const LINKER_SCRIPT: &str = include_str!("../../../firmware/memory-bootloader.x");

/// The descriptor of an image sealed for `product_id`.
fn descriptor_of(product_id: u32) -> [u8; DESCRIPTOR_LEN] {
    let meta = ImageMeta {
        product_id,
        version: 0x0001_0203,
        security_counter: 0,
    };
    let image = build_image(&[0xAA; 64], &STM32G0B1CE_IN_PLACE, &meta, &Signer::Unsigned)
        .expect("a small payload fits the slot");
    *image
        .last_chunk::<DESCRIPTOR_LEN>()
        .expect("an image is longer than its descriptor")
}

#[test]
fn a_sealed_image_tells_its_version() {
    let image = running_image(&descriptor_of(PRODUCT_ID)).expect("sealed for this board");
    assert_eq!(image.version, 0x0001_0203);
    assert_eq!(image.geometry_id, GEOMETRY_ID);
}

#[test]
fn erased_flash_and_another_product_tell_nothing() {
    assert_eq!(running_image(&[0xFF; DESCRIPTOR_LEN]), None);
    assert_eq!(running_image(&descriptor_of(PRODUCT_ID + 1)), None);
}

#[test]
fn the_updater_is_the_one_the_link_reaches() {
    for link in [Link::Usb, Link::Can] {
        assert_eq!(reboot_target(link, Asked::App), Target::App);
    }
    assert_eq!(
        reboot_target(Link::Can, Asked::Updater),
        Target::CanBootloader
    );
    assert_eq!(reboot_target(Link::Usb, Asked::Updater), Target::RomUsb);
}

#[test]
fn the_applications_request_keeps_the_bootloader() {
    let word = word_after(BootWord::default(), Decision::Start).reboot(Reboot::Rom);
    assert_eq!(
        decide(word, Image::Verified, Call::NotHeard),
        Decision::Stay(Reason::Requested)
    );
}

#[test]
fn one_working_link_or_a_minute_makes_the_application_healthy() {
    assert!(!Answers::default().proves_healthy());
    for (usb, can, steady) in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
        (true, true, true),
    ] {
        assert!(Answers { usb, can, steady }.proves_healthy());
    }
}

#[test]
fn the_linker_script_is_the_slot() {
    let flash = format!(
        "FLASH : ORIGIN = 0x{APP_START:08X}, LENGTH = {}",
        SLOT_LEN - DESCRIPTOR_LEN as u32
    );
    assert!(LINKER_SCRIPT.contains(&flash), "{flash}");
    assert_eq!(DESCRIPTOR_ADDR, 0x0807_D780);
    let ram = format!(
        "RAM : ORIGIN = 0x20000000, LENGTH = {}",
        ROM_ORDER_ADDR - 0x2000_0000
    );
    assert!(LINKER_SCRIPT.contains(&ram), "{ram}");
    let assert = format!("ASSERT(__etext <= 0x{APP_CODE_END:08X},");
    assert!(LINKER_SCRIPT.contains(&assert), "{assert}");
    assert!(LINKER_SCRIPT.contains("ES0548 2.2.10"));
}
