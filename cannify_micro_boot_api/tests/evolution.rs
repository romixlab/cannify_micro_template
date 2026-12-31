//! The bootloader's API compared with its snapshots in `api_snapshots/` (`just api-check`). `just api-save` saves the
//! current version's snapshot.

#[test]
fn api_evolution() {
    wire_weaver_evolution::Check::new(env!("CARGO_MANIFEST_DIR"))
        .require_current(true)
        .assert();
}
