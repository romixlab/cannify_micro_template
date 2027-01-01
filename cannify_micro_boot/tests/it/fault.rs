//! The fault record in its register, and its text in the last-reset report.

use cannify_micro_boot::fault::{FaultRecord, Outcome, Refusal, StartFault, write_report};

const REFUSALS: [Refusal; 11] = [
    Refusal::BadMagic,
    Refusal::BadFormat,
    Refusal::Reserved,
    Refusal::WrongProduct,
    Refusal::GeometryMismatch,
    Refusal::BadLength,
    Refusal::WrongScheme,
    Refusal::BadSeal,
    Refusal::RolledBack,
    Refusal::HashMismatch,
    Refusal::WrongVectors,
];

fn records() -> impl Iterator<Item = FaultRecord> {
    let faults = [
        StartFault::Unreadable { offset: 0x5800 },
        StartFault::Flash { offset: 0 },
        // the last double word of the flash
        StartFault::Flash { offset: 0x7_FFF8 },
        StartFault::NeverHealthy,
    ];
    faults
        .into_iter()
        .chain(REFUSALS.map(StartFault::Refused))
        .flat_map(|fault| {
            [
                Outcome::Passed,
                Outcome::CheckAgain(1),
                Outcome::CheckAgain(2),
                Outcome::Rom,
            ]
            .map(|outcome| FaultRecord { fault, outcome })
        })
}

#[test]
fn every_record_survives_the_register() {
    for record in records() {
        assert_eq!(FaultRecord::from_word(record.word()), Some(record));
    }
}

#[test]
fn a_probe_reads_the_documented_bits() {
    // the table in src/fault.rs and the examples in swap_bootloader/README.md
    for (word, fault, outcome) in [
        (
            0xB127_0001,
            StartFault::Refused(Refusal::BadMagic),
            Outcome::Rom,
        ),
        (
            0xB120_0B00,
            StartFault::Unreadable { offset: 0x5800 },
            Outcome::Passed,
        ),
        (
            0xB12B_0800,
            StartFault::Flash { offset: 0x4000 },
            Outcome::Rom,
        ),
        (0xB12F_0000, StartFault::NeverHealthy, Outcome::Rom),
    ] {
        assert_eq!(FaultRecord { fault, outcome }.word(), word, "{word:#010x}");
    }
}

#[test]
fn other_register_contents_are_no_record() {
    // erased, random (ES0548 2.2.11), a counter of an older firmware, and a refusal without a meaning
    for word in [0, u32::MAX, 0x1234_8003, 7, 0xB127_0000, 0xB127_000C] {
        assert_eq!(FaultRecord::from_word(word), None, "{word:#010x}");
    }
}

fn report(record: FaultRecord, crash: &str) -> String {
    let mut out = String::new();
    write_report(&mut out, record, crash).expect("a String takes every text");
    out
}

#[test]
fn the_report_says_why_and_what_came_after() {
    let record = FaultRecord {
        fault: StartFault::Flash { offset: 0x4000 },
        outcome: Outcome::Rom,
    };
    assert_eq!(
        report(record, ""),
        "bootloader: flash error at 0x04000, went to the ROM bootloader"
    );
    assert_eq!(
        report(record, "index out of bounds"),
        "bootloader: flash error at 0x04000, went to the ROM bootloader; index out of bounds"
    );
}

#[test]
fn every_report_fits_into_the_message_of_the_api() {
    // `ww_firmware_info::ResetRecord::message` is bound to 128 bytes
    let long_crash = "\u{20ac}".repeat(128);
    for record in records() {
        let text = report(record, "");
        assert!(text.len() <= 90, "{text}");
        let cut = report(record, &long_crash);
        assert!(cut.len() <= 128, "{} bytes: {cut}", cut.len());
        assert!(cut.starts_with(&text), "{cut}");
    }
}
