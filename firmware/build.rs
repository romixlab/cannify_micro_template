use std::path::PathBuf;
use std::{env, fs};

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    // Put memory.x on the linker search path (link.x from cortex-m-rt INCLUDEs it); with the feature `bootloader`
    // the program is linked for its slot behind the CAN bootloader, with `swap` for the one behind the swap
    // bootloader. No file here is called memory.x: the linker looks in this folder first and would take it for all
    let memory: &[u8] = if env::var_os("CARGO_FEATURE_BOOTLOADER").is_some() {
        include_bytes!("memory-bootloader.x")
    } else if env::var_os("CARGO_FEATURE_SWAP").is_some() {
        // the slot is nearly full: functions with the same code are kept once
        println!("cargo:rustc-link-arg-bins=--icf=all");
        include_bytes!("memory-swap.x")
    } else {
        include_bytes!("memory-standalone.x")
    };
    fs::write(out.join("memory.x"), memory).unwrap();
    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo:rerun-if-changed=memory-standalone.x");
    println!("cargo:rerun-if-changed=memory-bootloader.x");
    println!("cargo:rerun-if-changed=memory-swap.x");

    println!("cargo:rustc-link-arg=--nmagic");
    println!("cargo:rustc-link-arg=-Tlink.x");
    println!("cargo:rustc-link-arg=-Tdefmt.x");
    println!("cargo:rustc-link-arg=-Tcnt.x"); // counters index allocation (cnt crate)
    // GNU build id: the firmware's identity (memory.x keeps it in flash), a host finds the ELF by it
    println!("cargo:rustc-link-arg=--build-id=sha1");

    // Name, version, git commit and build time for ww_firmware_info::firmware_summary!() (FirmwareInfo in src/ww.rs)
    let mut facts = Vec::new();
    ww_firmware_info::build::emit(&mut facts).unwrap();
    let facts = String::from_utf8(facts).unwrap();
    // the version is the release's, not the one of this crate
    for line in facts.lines().filter(|l| !l.contains("=WW_FW_VERSION_")) {
        println!("{line}");
    }
    for (part, value) in release_version() {
        println!("cargo:rustc-env=WW_FW_VERSION_{part}={value}");
    }
}

/// The version of the release, from `[workspace.package]` of the Cargo.toml at the root.
fn release_version() -> [(&'static str, String); 4] {
    println!("cargo:rerun-if-changed=../Cargo.toml");
    let manifest = fs::read_to_string("../Cargo.toml").unwrap();
    let version = manifest
        .lines()
        .skip_while(|line| line.trim() != "[workspace.package]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .find_map(|line| line.strip_prefix("version = \"")?.split_once('"'))
        .expect("the root's Cargo.toml has a version in [workspace.package]")
        .0;
    let version = version.split_once('+').map_or(version, |(v, _)| v);
    let (numbers, pre) = version.split_once('-').unwrap_or((version, ""));
    let [major, minor, patch] = numbers.split('.').collect::<Vec<_>>()[..] else {
        panic!("version {version}: not x.y.z");
    };
    [
        ("MAJOR", major.into()),
        ("MINOR", minor.into()),
        ("PATCH", patch.into()),
        ("PRE", pre.into()),
    ]
}
