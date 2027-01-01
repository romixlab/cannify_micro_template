//! `cannify_micro_image LAYOUT ELF FIRMWARE_CARGO_TOML IMAGE`: seals the firmware into the image of its whole slot,
//! unsigned, with the firmware's version. The layout is `in-place` behind the CAN bootloader (`just app-image`), or
//! `swap` behind the swap bootloader (`just swap-image`).

use anyhow::{Context as _, Result, bail};
use cannify_micro_boot::{PRODUCT_ID, swap};
use chunky::FlashGeometry;
use chunky::chips::STM32G0B1CE_IN_PLACE;
use chunky_server::{ImageMeta, Signer, build_image, payload_from_elf};

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let (Some(layout), Some(elf), Some(manifest), Some(out), None) = (
        args.next(),
        args.next(),
        args.next(),
        args.next(),
        args.next(),
    ) else {
        bail!("usage: cannify_micro_image in-place|swap ELF FIRMWARE_CARGO_TOML IMAGE")
    };
    let geometry = geometry(layout.to_str().context("the layout is not UTF-8")?)?;
    let manifest =
        std::fs::read_to_string(&manifest).context("reading the firmware's Cargo.toml")?;
    let version = package_version(&manifest)?;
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

/// The `version` of `[package]` in a Cargo.toml, packed as `ww` does: major << 16 | minor << 8 | patch.
fn package_version(manifest: &str) -> Result<u32> {
    let text = manifest
        .lines()
        .skip_while(|line| line.trim() != "[package]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .find_map(|line| line.strip_prefix("version = \""))
        .and_then(|rest| rest.split_once('"'))
        .map(|(version, _)| version)
        .context("no `version = \"x.y.z\"` in [package]")?;
    let mut parts = text.split('.');
    let (Some(major), Some(minor), Some(patch), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        bail!("version {text}: not x.y.z")
    };
    let major: u16 = major.parse().context("major version")?;
    let minor: u8 = minor.parse().context("minor version")?;
    let patch: u8 = patch.parse().context("patch version")?;
    Ok(u32::from(major) << 16 | u32::from(minor) << 8 | u32::from(patch))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_of_the_package_is_packed() {
        let manifest = "[package]\nname = \"a\"\nversion = \"1.2.3\"\n[dependencies]\n";
        assert_eq!(package_version(manifest).unwrap(), 0x0001_0203);
    }

    #[test]
    fn a_version_of_another_table_or_form_is_refused() {
        assert!(package_version("[package]\n[dependencies]\nversion = \"1.2.3\"\n").is_err());
        assert!(package_version("[package]\nversion = \"1.2\"\n").is_err());
        assert!(package_version("[package]\nversion = \"1.256.0\"\n").is_err());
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
