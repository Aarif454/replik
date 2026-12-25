//! Gives replik.exe its icon, without any resource compiler: the linker accepts
//! a compiled resource file, whose format is simple enough to write by hand.

#[path = "src/logo.rs"]
#[allow(dead_code)]
mod logo;

const ICON: u16 = 3;
const ICON_GROUP: u16 = 14;

fn resource(out: &mut Vec<u8>, kind: u16, name: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    [0xFFFF, kind, 0xFFFF, name].iter().for_each(|v| out.extend(v.to_le_bytes()));
    out.extend([0; 16]);
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

/// An icon image is a bitmap, bottom line first, followed by an unused mask.
fn bitmap(size: usize) -> Vec<u8> {
    let pixels = logo::draw(size, true, true);
    let mut out = Vec::new();
    for v in [40, size as u32, size as u32 * 2, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
        out.extend(v.to_le_bytes());
    }
    for line in pixels.chunks_exact(size * 4).rev() {
        out.extend(line.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]));
    }
    out.resize(out.len() + size.div_ceil(32) * 4 * size, 0);
    out
}

fn main() {
    println!("cargo:rerun-if-changed=src/logo.rs");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let sizes = [16usize, 24, 32, 48, 64, 256];
    let mut out = Vec::new();
    resource(&mut out, 0, 0, &[]);
    let mut group = Vec::new();
    [0u16, 1, sizes.len() as u16].iter().for_each(|v| group.extend(v.to_le_bytes()));
    for (i, &size) in sizes.iter().enumerate() {
        let image = bitmap(size);
        resource(&mut out, ICON, i as u16 + 1, &image);
        group.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        group.extend((image.len() as u32).to_le_bytes());
        group.extend((i as u16 + 1).to_le_bytes());
    }
    resource(&mut out, ICON_GROUP, 1, &group);
    let path = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("replik.res");
    std::fs::write(&path, out).unwrap();
    println!("cargo:rustc-link-arg-bins={}", path.display());
}
