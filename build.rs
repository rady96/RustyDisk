use std::{env, fs};

/// One entry of the version details that Windows shows in a file's properties. `len` counts letters for text.
fn entry(key: &str, len: usize, text: bool, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0; 6];
    out.extend(key.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    for part in std::iter::once(value).chain(children.iter().map(Vec::as_slice)) {
        out.resize(out.len().next_multiple_of(4), 0);
        out.extend(part);
    }
    for (at, v) in [(0, out.len()), (2, len), (4, text as usize)] {
        out[at..at + 2].copy_from_slice(&(v as u16).to_le_bytes());
    }
    out
}

fn version_info() -> Vec<u8> {
    let var = |n: &str| env::var(format!("CARGO_PKG_{n}")).unwrap();
    let n = |s: &str| var(s).parse::<u32>().unwrap();
    let (high, low) = (n("VERSION_MAJOR") << 16 | n("VERSION_MINOR"), n("VERSION_PATCH") << 16);
    let fixed: Vec<u8> = [0xFEEF04BD, 0x10000, high, low, high, low, 0x3F, 0, 0x40004, 1, 0, 0, 0].iter().flat_map(|v: &u32| v.to_le_bytes()).collect();
    let texts = [
        ("CompanyName", "RustyDisk open source project".into()),
        ("FileDescription", "RustyDisk disk manager".into()),
        ("FileVersion", var("VERSION")),
        ("InternalName", "rustydisk".into()),
        ("LegalCopyright", "MIT License".into()),
        ("OriginalFilename", "rustydisk.exe".into()),
        ("ProductName", "RustyDisk".into()),
        ("ProductVersion", var("VERSION")),
        ("Comments", var("REPOSITORY")),
    ];
    let texts: Vec<_> = texts.iter().map(|(k, v)| {
        let v: Vec<u16> = v.encode_utf16().chain([0]).collect();
        entry(k, v.len(), true, &v.iter().flat_map(|c| c.to_le_bytes()).collect::<Vec<_>>(), &[])
    }).collect();
    // 0409 is English, 04B0 is Unicode.
    let strings = entry("StringFileInfo", 0, true, &[], &[entry("040904B0", 0, true, &[], &texts)]);
    let vars = entry("VarFileInfo", 0, true, &[], &[entry("Translation", 4, false, &[0x09, 0x04, 0xB0, 0x04], &[])]);
    entry("VS_VERSION_INFO", fixed.len(), false, &fixed, &[strings, vars])
}

/// Turns app.ico and the version into the resource format the linker takes, so no resource compiler is needed.
fn resources(ico: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut add = |kind: u16, id: u16, data: &[u8]| {
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(32u32.to_le_bytes());
        for v in [0xFFFF, kind, 0xFFFF, id, 0, 0, 0x1010, 0x0409, 0, 0, 0, 0] {
            out.extend(v.to_le_bytes());
        }
        out.extend(data);
        out.resize(out.len().next_multiple_of(4), 0);
    };
    add(0, 0, &[]); // marks the file as 32-bit resources
    let mut group = ico[..6].to_vec();
    for (n, e) in ico[6..].chunks(16).take(ico[4] as usize).enumerate() {
        let at = |i: usize| u32::from_le_bytes(e[i..i + 4].try_into().unwrap()) as usize;
        add(3, n as u16 + 1, &ico[at(12)..at(12) + at(8)]);
        group.extend(&e[..12]);
        group.extend((n as u16 + 1).to_le_bytes());
    }
    add(14, 1, &group);
    add(16, 1, &version_info());
    out
}

fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=app.ico");
    if env::var("CARGO_CFG_WINDOWS").is_err() {
        return;
    }
    let dir = env::var("CARGO_MANIFEST_DIR").unwrap();
    let res = format!("{}\\app.res", env::var("OUT_DIR").unwrap());
    fs::write(&res, resources(&fs::read("app.ico").unwrap())).unwrap();
    println!("cargo:rustc-link-arg-bins={res}");
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTUAC:NO");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{dir}\\app.manifest");
}
