//! The start decision of the swap bootloader, and the places the two programs are linked for.

use cannify_micro_boot::swap::{
    APP_CODE_END, APP_LEN, APP_START, Decision, FLASH_START, GEOMETRY, SETTINGS_OFFSET, Slot,
    decide,
};
use cannify_micro_boot::{BOOT_LOOP_LIMIT, BootWord, Reboot};

/// The linker script of the firmware for two slots.
const APP_SCRIPT: &str = include_str!("../../../firmware/memory-swap.x");
/// The linker script of the swap bootloader.
const BOOTLOADER_SCRIPT: &str = include_str!("../../../swap_bootloader/memory.x");

/// The word and the decisions after `starts` starts of `slot` that never became healthy.
fn start_again(mut word: BootWord, slot: Slot, starts: u8) -> (BootWord, Vec<Decision>) {
    let decisions = (0..starts)
        .map(|_| {
            let (next, decision) = decide(word, slot);
            word = next;
            decision
        })
        .collect();
    (word, decisions)
}

#[test]
fn a_verified_image_starts_and_is_counted() {
    for slot in [Slot::Trial, Slot::BroughtBack, Slot::Settled] {
        let (word, decision) = decide(BootWord::default(), slot);
        assert_eq!(decision, Decision::Start, "{slot:?}");
        assert_eq!(word.unhealthy_boots, 1, "{slot:?}");
    }
}

#[test]
fn a_settled_image_that_loops_ends_in_the_rom_bootloader() {
    let (word, decisions) = start_again(BootWord::default(), Slot::Settled, BOOT_LOOP_LIMIT);
    assert!(decisions.iter().all(|d| *d == Decision::Start));
    let (word, decision) = decide(word, Slot::Settled);
    assert_eq!(decision, Decision::Rom);
    assert!(word.rom_request, "the next run carries it out");
    // after the ROM bootloader the application gets all its starts again
    assert_eq!(
        decide(word.take_request(), Slot::Settled).1,
        Decision::Start
    );
}

#[test]
fn a_healthy_image_is_never_given_up() {
    let mut word = BootWord::default();
    for _ in 0..20 {
        let (next, decision) = decide(word, Slot::Settled);
        assert_eq!(decision, Decision::Start);
        word = next.healthy();
    }
}

#[test]
fn another_image_gets_a_count_of_its_own() {
    for slot in [Slot::Trial, Slot::BroughtBack] {
        let (looped, _) = start_again(BootWord::default(), Slot::Settled, BOOT_LOOP_LIMIT);
        let (word, decision) = decide(looped, slot);
        assert_eq!(decision, Decision::Start, "{slot:?}");
        assert_eq!(word.unhealthy_boots, 1, "{slot:?}");
    }
}

#[test]
fn no_image_ends_in_the_rom_bootloader() {
    let (word, decision) = decide(BootWord::default(), Slot::Missing);
    assert_eq!(decision, Decision::Rom);
    assert!(word.rom_request);
}

#[test]
fn a_start_leaves_no_request_behind() {
    let word = BootWord::default().reboot(Reboot::Rom);
    assert!(!decide(word, Slot::Settled).0.rom_request);
}

#[test]
fn the_linker_scripts_are_the_layout() {
    let app = format!("FLASH : ORIGIN = 0x{APP_START:08X}, LENGTH = {APP_LEN}");
    assert!(APP_SCRIPT.contains(&app), "{app}");
    let code = format!("ASSERT(__etext <= 0x{APP_CODE_END:08X},");
    assert!(APP_SCRIPT.contains(&code), "{code}");
    let state = GEOMETRY.state.offset;
    assert_eq!(state, 16 * 1024);
    assert!(BOOTLOADER_SCRIPT.contains("FLASH : ORIGIN = 0x08000000, LENGTH = 16K"));
    let blank = format!(
        "BLANK : ORIGIN = 0x{:08X}, LENGTH = {}K",
        FLASH_START + state,
        (GEOMETRY.active.offset - state) / 1024
    );
    assert!(BOOTLOADER_SCRIPT.contains(&blank), "{blank}");
    let settings = format!(
        "SETTINGS : ORIGIN = 0x{:08X}, LENGTH = 8K",
        FLASH_START + SETTINGS_OFFSET
    );
    assert!(APP_SCRIPT.contains(&settings), "{settings}");
}
