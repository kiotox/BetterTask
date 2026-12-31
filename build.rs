//! Graba en el `.exe` los datos que enseña Windows en Propiedades → Detalles.
//! El número sale de `Cargo.toml`. El `.res` se escribe aquí mismo porque rustup no trae
//! compilador de recursos; lld lo enlaza tal cual.

use std::path::Path;

const SPANISH: u16 = 0x0C0A;
const UTF16: u16 = 1200;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let version = env("CARGO_PKG_VERSION");
    let part = |name: &str| env(name).parse::<u16>().expect("versión no numérica");
    let numbers = [part("CARGO_PKG_VERSION_MAJOR"), part("CARGO_PKG_VERSION_MINOR"), part("CARGO_PKG_VERSION_PATCH"), 0];

    let path = Path::new(&env("OUT_DIR")).join("version.res");
    std::fs::write(&path, res(&version_info(numbers, &version))).expect("no se pudo escribir version.res");
    println!("cargo:rustc-link-arg-bins={}", path.display());
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("falta {name}"))
}

/// Archivo `.res`: una entrada vacía obligatoria y la de tipo VERSIONINFO (16) con id 1.
fn res(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (kind, id, flags, lang, data) in [(0u16, 0u16, 0u16, 0u16, &[][..]), (16, 1, 0x30, SPANISH, data)] {
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(32u32.to_le_bytes());
        push(&mut out, &[0xFFFF, kind, 0xFFFF, id]);
        out.extend(0u32.to_le_bytes());
        push(&mut out, &[flags, lang]);
        out.extend([0; 8]);
        out.extend(data);
        align(&mut out);
    }
    out
}

fn version_info(v: [u16; 4], version: &str) -> Vec<u8> {
    let high = (v[0] as u32) << 16 | v[1] as u32;
    let low = (v[2] as u32) << 16 | v[3] as u32;
    // VS_FIXEDFILEINFO: firma, estructura, versiones, máscara, marcas, Windows NT, aplicación
    let fixed: Vec<u8> = [0xFEEF_04BD, 0x0001_0000, high, low, high, low, 0x3F, 0, 0x0004_0004, 1, 0, 0, 0]
        .iter()
        .flat_map(|n: &u32| n.to_le_bytes())
        .collect();

    let strings = [
        ("FileDescription", "BetterTask"),
        ("FileVersion", version),
        ("InternalName", "BetterTask"),
        ("OriginalFilename", "BetterTask.exe"),
        ("ProductName", "BetterTask"),
        ("ProductVersion", version),
    ];
    let strings: Vec<Vec<u8>> = strings.iter().map(|(key, text)| {
        let text = wide(text);
        // En los textos la longitud se cuenta en letras, no en bytes
        block(key, true, (text.len() / 2) as u16, &text, &[])
    }).collect();
    let table = block(&format!("{SPANISH:04X}{UTF16:04X}"), true, 0, &[], &strings);

    let mut language = Vec::new();
    push(&mut language, &[SPANISH, UTF16]);
    let translation = block("Translation", false, 4, &language, &[]);

    block("VS_VERSION_INFO", false, fixed.len() as u16, &fixed, &[
        block("StringFileInfo", true, 0, &[], &[table]),
        block("VarFileInfo", true, 0, &[], &[translation]),
    ])
}

/// Pieza común del formato: longitud, tamaño del valor, tipo, nombre, valor e hijas,
/// con cada parte alineada a 4 bytes.
fn block(key: &str, text: bool, value_len: u16, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    push(&mut out, &[0, value_len, text as u16]);
    out.extend(wide(key));
    align(&mut out);
    out.extend(value);
    for child in children {
        align(&mut out);
        out.extend(child);
    }
    let len = out.len() as u16;
    out[..2].copy_from_slice(&len.to_le_bytes());
    out
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

fn push(out: &mut Vec<u8>, words: &[u16]) {
    out.extend(words.iter().flat_map(|w| w.to_le_bytes()));
}

fn align(out: &mut Vec<u8>) {
    out.resize(out.len().next_multiple_of(4), 0);
}
