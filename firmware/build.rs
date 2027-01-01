use std::path::PathBuf;
use std::{env, fs};

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    // Put memory.x on the linker search path (link.x from cortex-m-rt INCLUDEs it); with the feature `bootloader`
    // the program is linked for its slot behind the CAN bootloader, with `swap` for the one behind the swap bootloader. No file here is called memory.x: the linker looks
    // in this folder first and would take it for both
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
    ww_firmware_info::build::emit(std::io::stdout().lock()).unwrap();
}
