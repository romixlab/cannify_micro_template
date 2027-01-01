//! The start decision of the swap bootloader, and the places the two programs are linked for.

use cannify_micro_boot::fault::{FaultRecord, Outcome, Refusal, StartFault};
use cannify_micro_boot::swap::{
    APP_CODE_END, APP_LEN, APP_START, Decision, FLASH_START, GEOMETRY, Next, SETTINGS_OFFSET, Slot,
    decide, refused,
};
use cannify_micro_boot::{BOOT_LOOP_LIMIT, BootWord, Reboot};
use chunky::descriptor::ImageError;

/// The linker script of the firmware for two slots.
const APP_SCRIPT: &str = include_str!("../../../firmware/memory-swap.x");
/// The linker script of the swap bootloader.
const BOOTLOADER_SCRIPT: &str = include_str!("../../../swap_bootloader/memory.x");

const EMPTY: StartFault = StartFault::Refused(Refusal::BadMagic);

/// The two backup registers, which a reset by software keeps.
#[derive(Default)]
struct Registers {
    word: u32,
    fault: u32,
}

impl Registers {
    /// One start of the bootloader that found `checked`, as its main does it.
    fn start(&mut self, checked: Result<Slot, StartFault>) -> Decision {
        let Next {
            word,
            record,
            decision,
        } = decide(BootWord::from_word(self.word), self.record(), checked);
        self.word = word.word();
        if let Some(record) = record {
            self.fault = record.word();
        }
        decision
    }

    fn record(&self) -> Option<FaultRecord> {
        FaultRecord::from_word(self.fault)
    }

    fn word(&self) -> BootWord {
        BootWord::from_word(self.word)
    }

    /// The application says that it works.
    fn healthy(&mut self) {
        self.word = self.word().healthy().word();
    }
}

fn record(fault: StartFault, outcome: Outcome) -> Option<FaultRecord> {
    Some(FaultRecord { fault, outcome })
}

#[test]
fn a_verified_image_starts_and_is_counted() {
    for slot in [Slot::Trial, Slot::BroughtBack, Slot::Settled] {
        let mut board = Registers::default();
        assert_eq!(board.start(Ok(slot)), Decision::Start, "{slot:?}");
        assert_eq!(board.word().unhealthy_boots, 1, "{slot:?}");
        assert_eq!(board.record(), None, "{slot:?}");
    }
}

#[test]
fn a_settled_image_that_loops_ends_in_the_rom_bootloader() {
    let mut board = Registers::default();
    for _ in 0..BOOT_LOOP_LIMIT {
        assert_eq!(board.start(Ok(Slot::Settled)), Decision::Start);
    }
    assert_eq!(board.start(Ok(Slot::Settled)), Decision::Rom);
    assert!(board.word().rom_request, "the next run carries it out");
    let never_healthy = record(StartFault::NeverHealthy, Outcome::Rom);
    assert_eq!(board.record(), never_healthy);
    // after the ROM bootloader the application gets all its starts again, and can still report why
    board.word = board.word().take_request().word();
    assert_eq!(board.start(Ok(Slot::Settled)), Decision::Start);
    assert_eq!(board.record(), never_healthy);
}

#[test]
fn a_healthy_image_is_never_given_up() {
    let mut board = Registers::default();
    for _ in 0..20 {
        assert_eq!(board.start(Ok(Slot::Settled)), Decision::Start);
        board.healthy();
    }
}

#[test]
fn another_image_gets_a_count_of_its_own() {
    for slot in [Slot::Trial, Slot::BroughtBack] {
        let mut board = Registers::default();
        for _ in 0..BOOT_LOOP_LIMIT {
            board.start(Ok(Slot::Settled));
        }
        assert_eq!(board.start(Ok(slot)), Decision::Start, "{slot:?}");
        assert_eq!(board.word().unhealthy_boots, 1, "{slot:?}");
    }
}

#[test]
fn one_failed_check_of_an_intact_slot_does_not_give_it_up() {
    for fault in [
        EMPTY,
        StartFault::Unreadable { offset: 0x5800 },
        StartFault::Flash { offset: 0x4000 },
    ] {
        let mut board = Registers::default();
        assert_eq!(board.start(Err(fault)), Decision::CheckAgain, "{fault:?}");
        assert!(!board.word().rom_request, "{fault:?}");
        assert_eq!(board.start(Ok(Slot::Settled)), Decision::Start, "{fault:?}");
        assert_eq!(board.record(), record(fault, Outcome::Passed));
    }
}

#[test]
fn a_slot_that_fails_every_check_ends_in_the_rom_bootloader() {
    let broken = StartFault::Refused(Refusal::HashMismatch);
    for fault in [EMPTY, broken, StartFault::Flash { offset: 0x4000 }] {
        let mut board = Registers::default();
        for failed in 1..BOOT_LOOP_LIMIT {
            assert_eq!(board.start(Err(fault)), Decision::CheckAgain, "{fault:?}");
            assert_eq!(board.record(), record(fault, Outcome::CheckAgain(failed)));
        }
        assert_eq!(board.start(Err(fault)), Decision::Rom, "{fault:?}");
        assert!(board.word().rom_request, "the next run carries it out");
        assert_eq!(board.record(), record(fault, Outcome::Rom));
        // after the ROM bootloader the checks are counted anew
        board.word = board.word().take_request().word();
        assert_eq!(board.start(Err(fault)), Decision::CheckAgain, "{fault:?}");
    }
}

#[test]
fn only_failed_checks_in_a_row_count() {
    let mut board = Registers::default();
    for _ in 0..10 {
        for _ in 1..BOOT_LOOP_LIMIT {
            assert_eq!(board.start(Err(EMPTY)), Decision::CheckAgain);
        }
        assert_eq!(board.start(Ok(Slot::Settled)), Decision::Start);
        board.healthy();
    }
}

#[test]
fn a_failed_check_is_no_start_of_the_application() {
    let mut board = Registers::default();
    board.start(Ok(Slot::Settled));
    board.start(Err(EMPTY));
    assert_eq!(board.word().unhealthy_boots, 1);
}

#[test]
fn a_start_leaves_no_request_behind() {
    let word = BootWord::default().reboot(Reboot::Rom);
    let next = decide(word, None, Ok(Slot::Settled));
    assert!(!next.word.rom_request);
}

#[test]
fn a_flash_error_is_told_with_its_address() {
    let offset = 0x3_FFF8;
    assert_eq!(
        refused(ImageError::Unreadable, offset),
        StartFault::Unreadable { offset }
    );
    assert_eq!(
        refused(ImageError::HashMismatch, offset),
        StartFault::Refused(Refusal::HashMismatch)
    );
}

#[test]
fn the_linker_scripts_are_the_layout() {
    let app = format!("FLASH : ORIGIN = 0x{APP_START:08X}, LENGTH = {APP_LEN}");
    assert!(APP_SCRIPT.contains(&app), "{app}");
    let code = format!("ASSERT(__etext <= 0x{APP_CODE_END:08X},");
    assert!(APP_SCRIPT.contains(&code), "{code}");
    // the counters end before the register of the fault record, 0x4000B10C
    assert!(APP_SCRIPT.contains("BKPSRAM : ORIGIN = 0x4000B100, LENGTH = 0xC"));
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
