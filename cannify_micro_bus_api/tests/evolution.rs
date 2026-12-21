//! The bus API compared with its snapshots in `api_snapshots/` (`just api-check`), the same check as the device's API:
//! groups and sync points are append-only. `just api-save` saves the current version's snapshot.

#[test]
fn api_evolution() {
    wire_weaver_evolution::Check::new(env!("CARGO_MANIFEST_DIR"))
        .require_current(true)
        .assert();
}
