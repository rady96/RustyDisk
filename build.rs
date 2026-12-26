use std::{env, fs};

/// Turns app.ico into the resource format the linker takes, so no resource compiler is needed.
fn icon_resource(ico: &[u8]) -> Vec<u8> {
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
    fs::write(&res, icon_resource(&fs::read("app.ico").unwrap())).unwrap();
    println!("cargo:rustc-link-arg-bins={res}");
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTUAC:NO");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{dir}\\app.manifest");
}
