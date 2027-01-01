//! The start decision of the bootloader.

mod app;
mod swap;

use cannify_micro_boot::{
    BOOT_LOOP_LIMIT, BootWord, Call, Decision, Image, Reason, Reboot, Vectors, decide, word_after,
    word_found, word_released,
};

/// The word after `starts` starts of the application that never became healthy.
fn started(starts: u8) -> BootWord {
    (0..starts).fold(BootWord::default(), |word, _| {
        word_after(word, Decision::Start)
    })
}

/// Every word that differs in what the decision looks at.
fn words() -> impl Iterator<Item = BootWord> {
    (0..=15).flat_map(|unhealthy_boots| {
        [false, true].map(|rom_request| BootWord {
            rom_request,
            fell_back: false,
            unhealthy_boots,
        })
    })
}

/// The reset pin follows every reset (PINRSTF).
const PIN: u32 = 1 << 26;
const POWER: u32 = 1 << 27;
const SOFTWARE: u32 = 1 << 28;
const WATCHDOG: u32 = 1 << 29;

#[test]
fn losing_the_power_is_no_crash() {
    for starts in 0..=BOOT_LOOP_LIMIT {
        let kept = started(starts).word();
        assert_eq!(word_found(kept, PIN | POWER), BootWord::default());
    }
}

#[test]
fn a_crash_after_a_power_on_counts() {
    // nobody cleared the flags since the power came on
    for cause in [SOFTWARE, WATCHDOG, SOFTWARE | WATCHDOG] {
        let kept = started(BOOT_LOOP_LIMIT);
        assert_eq!(word_found(kept.word(), PIN | POWER | cause), kept);
        assert_eq!(word_found(kept.word(), PIN | cause), kept);
    }
}

#[test]
fn a_valid_image_starts() {
    assert_eq!(
        decide(BootWord::default(), Image::Verified, Call::NotHeard),
        Decision::Start
    );
}

#[test]
fn nothing_starts_an_image_that_is_not_verified() {
    for word in words() {
        for call in [Call::Heard, Call::NotHeard] {
            assert_eq!(
                decide(word, Image::Missing, call),
                Decision::Stay(Reason::NoImage),
                "{word:?} {call:?}"
            );
        }
    }
}

#[test]
fn the_applications_request_stays_once() {
    let word = BootWord::default().reboot(Reboot::Rom);
    let decision = decide(word, Image::Verified, Call::NotHeard);
    assert_eq!(decision, Decision::Stay(Reason::Requested));
    let next = word_after(word, decision);
    assert_eq!(
        decide(next, Image::Verified, Call::NotHeard),
        Decision::Start
    );
}

#[test]
fn three_starts_without_a_healthy_mark_stay_at_the_fourth() {
    assert_eq!(BOOT_LOOP_LIMIT, 3);
    for starts in 0..3 {
        assert_eq!(
            decide(started(starts), Image::Verified, Call::NotHeard),
            Decision::Start,
            "after {starts} starts"
        );
    }
    assert_eq!(
        decide(started(3), Image::Verified, Call::NotHeard),
        Decision::Stay(Reason::BootLoop)
    );
}

#[test]
fn a_boot_loop_stays_after_another_reset() {
    let word = started(3);
    let next = word_after(word, Decision::Stay(Reason::BootLoop));
    assert_eq!(
        decide(next, Image::Verified, Call::NotHeard),
        Decision::Stay(Reason::BootLoop)
    );
}

#[test]
fn a_healthy_mark_starts_the_count_over() {
    let word = started(2).healthy();
    assert_eq!(word.unhealthy_boots, 0);
    assert_eq!(
        decide(word, Image::Verified, Call::NotHeard),
        Decision::Start
    );
}

#[test]
fn a_call_stays_and_the_next_reset_starts() {
    let word = started(1);
    let decision = decide(word, Image::Verified, Call::Heard);
    assert_eq!(decision, Decision::Stay(Reason::Called));
    assert_eq!(
        decide(word_after(word, decision), Image::Verified, Call::NotHeard),
        Decision::Start
    );
}

#[test]
fn a_released_board_starts_from_every_word() {
    for word in words() {
        assert_eq!(
            decide(word_released(word), Image::Verified, Call::NotHeard),
            Decision::Start,
            "{word:?}"
        );
    }
}

#[test]
fn the_count_survives_the_register() {
    let word = started(3);
    assert_eq!(BootWord::from_word(word.word()), word);
}

#[test]
fn random_register_contents_are_no_request() {
    // ES0548 2.2.11: the backup registers can hold random values after a short power loss
    for raw in [0, u32::MAX, 0x1234_8003] {
        assert_eq!(
            decide(BootWord::from_word(raw), Image::Verified, Call::NotHeard),
            Decision::Start,
            "{raw:#010x}"
        );
    }
}

#[test]
fn only_vectors_of_the_slot_can_start() {
    const CODE: (u32, u32) = (0x0801_0000, 0x0804_0000);
    let good = Vectors {
        stack: 0x2002_4000,
        reset: 0x0801_00C1,
    };
    assert!(good.can_start(CODE.0, CODE.1));
    let bad = [
        // linked for the start of the flash
        Vectors {
            reset: 0x0800_00C1,
            ..good
        },
        // code in the second flash bank
        Vectors {
            reset: 0x0804_0001,
            ..good
        },
        // no Thumb bit
        Vectors {
            reset: 0x0801_00C0,
            ..good
        },
        Vectors {
            stack: 0x2000_0000,
            ..good
        },
        Vectors {
            stack: 0x2002_4008,
            ..good
        },
        Vectors {
            stack: 0x2000_1004,
            ..good
        },
        Vectors {
            stack: u32::MAX,
            reset: u32::MAX,
        },
    ];
    for vectors in bad {
        assert!(!vectors.can_start(CODE.0, CODE.1), "{vectors:x?}");
    }
}
