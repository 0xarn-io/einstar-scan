//! Gives the program file its icon, and tells Windows to open no console for it. Both go to the
//! linker as a resource file, which is simple enough to write here.

#[path = "../einstar-app/src/sign.rs"]
mod sign;

/// A console only where the program was started from one; a double click opens none. Windows
/// before 11 24H2 does not know this and opens one all the same. The other part gives messages
/// the look of today.
const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency><dependentAssembly>
    <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
  </dependentAssembly></dependency>
  <application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings>
    <consoleAllocationPolicy xmlns="http://schemas.microsoft.com/SMI/2024/WindowsSettings">detached</consoleAllocationPolicy>
  </windowsSettings></application>
</assembly>
"#;
const SIDES: [usize; 7] = [16, 20, 24, 32, 48, 64, 256];

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=../einstar-app/src/sign.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let mut file = Vec::new();
    entry(&mut file, 0, 0, &[]);
    // The program's own icon, which Windows takes as it is the first, and that of its files.
    for (n, drawn) in [(1, sign::rgba as fn(usize) -> Vec<u8>), (2, sign::sheet)] {
        // A picture for each size, and a list of them.
        let mut list = words(&[0, 1, SIDES.len() as u16]);
        for (k, side) in SIDES.into_iter().enumerate() {
            let (picture, number) = (picture(side, &drawn(side)), (n - 1) * SIDES.len() as u16 + k as u16 + 1);
            // 256 is written as 0.
            list.extend([side as u8, side as u8, 0, 0, 1, 0, 32, 0]);
            list.extend((picture.len() as u32).to_le_bytes());
            list.extend(words(&[number]));
            entry(&mut file, 3, number, &picture);
        }
        entry(&mut file, 14, n, &list);
    }
    entry(&mut file, 24, 1, MANIFEST.as_bytes());
    let path = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("program.res");
    std::fs::write(&path, file).unwrap();
    println!("cargo::rustc-link-arg-bins={}", path.display());
}

fn words(all: &[u16]) -> Vec<u8> {
    all.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// One resource with its heading, filled up to a multiple of four bytes.
fn entry(file: &mut Vec<u8>, kind: u16, name: u16, data: &[u8]) {
    file.extend((data.len() as u32).to_le_bytes());
    file.extend(32u32.to_le_bytes());
    file.extend(words(&[0xffff, kind, 0xffff, name, 0, 0, 0, 0x409]));
    file.extend([0; 8]);
    file.extend(data);
    file.resize(file.len().next_multiple_of(4), 0);
}

/// A picture as icons have it: a bitmap's heading, colours from the bottom up, and a mask that
/// the opacity makes needless.
fn picture(side: usize, rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for v in [40, side as u32, 2 * side as u32, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
        out.extend(v.to_le_bytes());
    }
    for row in rgba.chunks(4 * side).rev() {
        out.extend(row.chunks(4).flat_map(|p| [p[2], p[1], p[0], p[3]]));
    }
    out.resize(out.len() + side.div_ceil(32) * 4 * side, 0);
    out
}
