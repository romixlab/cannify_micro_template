//! `cannify_micro_image LAYOUT ELF IMAGE`: seals the firmware into the image of its whole slot,
//! unsigned, with the version of the release. The layout is `in-place` behind the CAN bootloader (`just app-image`), or
//! `swap` behind the swap bootloader (`just swap-image`).

use anyhow::{Context as _, Result, bail};
use cannify_micro_boot::{PRODUCT_ID, swap};
use chunky::FlashGeometry;
use chunky::chips::STM32G0B1CE_IN_PLACE;
use chunky_server::{ImageMeta, Signer, build_image, payload_from_elf};

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let (Some(layout), Some(elf), Some(out), None) =
        (args.next(), args.next(), args.next(), args.next())
    else {
        bail!("usage: cannify_micro_image in-place|swap ELF IMAGE")
    };
    let geometry = geometry(layout.to_str().context("the layout is not UTF-8")?)?;
    let version = release_version()?;
    let elf = std::fs::read(&elf).context("reading the ELF")?;
    let image = seal(&elf, geometry, version)?;
    let out = std::path::PathBuf::from(out);
    std::fs::write(&out, &image).context("writing the image")?;
    println!(
        "{}: {} bytes, product {PRODUCT_ID:#010x}, version {version:#08x}, unsigned",
        out.display(),
        image.len()
    );
    Ok(())
}

/// The flash layout called `name` on the command line.
fn geometry(name: &str) -> Result<&'static FlashGeometry> {
    match name {
        "in-place" => Ok(&STM32G0B1CE_IN_PLACE),
        "swap" => Ok(&swap::GEOMETRY),
        _ => bail!("layout {name}: not in-place or swap"),
    }
}

/// The image of the slot with the loadable bytes of `elf`. Refused: an ELF linked for another address, or with code
/// behind flash bank 1.
fn seal(elf: &[u8], geometry: &FlashGeometry, version: u32) -> Result<Vec<u8>> {
    let payload = payload_from_elf(elf, geometry)?;
    let meta = ImageMeta {
        product_id: PRODUCT_ID,
        version,
        security_counter: 0,
    };
    Ok(build_image(&payload, geometry, &meta, &Signer::Unsigned)?)
}

/// The version of the release, which is the one of this crate and of the firmware (firmware/build.rs), packed as `ww`
/// does: major << 16 | minor << 8 | patch.
fn release_version() -> Result<u32> {
    pack(
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH"),
    )
}

/// A version in the 32 bits that an image has for it.
fn pack(major: &str, minor: &str, patch: &str) -> Result<u32> {
    let major: u16 = major.parse().context("major version")?;
    let minor: u8 = minor.parse().context("minor version")?;
    let patch: u8 = patch.parse().context("patch version")?;
    Ok(u32::from(major) << 16 | u32::from(minor) << 8 | u32::from(patch))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_is_the_one_of_the_release() {
        let manifest = include_str!("../../Cargo.toml");
        let (_, package) = manifest.split_once("[workspace.package]").unwrap();
        let line = format!("\nversion = \"{}\"\n", env!("CARGO_PKG_VERSION"));
        assert!(package.starts_with(&line), "{line}");
        assert!(release_version().is_ok(), "it fits into an image");
    }

    #[test]
    fn a_version_is_packed_or_refused() {
        assert_eq!(pack("1", "2", "3").unwrap(), 0x0001_0203);
        assert!(pack("1", "256", "0").is_err());
    }

    #[test]
    fn something_that_is_no_elf_is_not_sealed() {
        for layout in ["in-place", "swap"] {
            assert!(seal(b"not an ELF", geometry(layout).unwrap(), 1).is_err());
        }
    }

    #[test]
    fn each_layout_has_a_geometry_of_its_own() {
        let in_place = geometry("in-place").unwrap();
        let swap = geometry("swap").unwrap();
        assert_ne!(in_place.id(), swap.id());
        assert!(geometry("bank").is_err());
    }
}
