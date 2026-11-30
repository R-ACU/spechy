//! Embeds the inner NSIS setup (env `SPECHY_PAYLOAD`), the version and the Windows resources
//! (icon, version info, manifest with asInvoker and per-monitor DPI awareness).
use std::{env, fs, path::{Path, PathBuf}};

fn read_version(conf: &Path) -> String {
    let text = fs::read_to_string(conf).unwrap_or_default();
    let key = "\"version\"";
    text.find(key)
        .and_then(|at| {
            let rest = &text[at + key.len()..];
            let start = rest.find('"')? + 1;
            let end = rest[start..].find('"')? + start;
            Some(rest[start..end].to_string())
        })
        .unwrap_or_else(|| "0.0.0".into())
}

fn main() {
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    for var in ["SPECHY_PAYLOAD", "SPECHY_VERSION", "SPECHY_EXE_BYTES"] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/setup.manifest");
    let conf = root.join("../src-tauri/tauri.conf.json");
    println!("cargo:rerun-if-changed={}", conf.display());

    let version = env::var("SPECHY_VERSION").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| read_version(&conf));
    let target = out.join("payload.bin");
    let payload_len = match env::var("SPECHY_PAYLOAD") {
        Ok(path) if !path.is_empty() => {
            println!("cargo:rerun-if-changed={path}");
            fs::copy(&path, &target).unwrap_or_else(|e| panic!("SPECHY_PAYLOAD {path}: {e}"))
        }
        _ => {
            fs::write(&target, b"").unwrap();
            0
        }
    };
    // Size of spechy.exe once installed, for the progress estimate. release.ps1 passes the real
    // value; NSIS packs the exe at roughly 2.5 : 1.
    let exe_bytes = env::var("SPECHY_EXE_BYTES").ok().and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(payload_len * 5 / 2);
    println!("cargo:rustc-env=SPECHY_VERSION={version}");
    println!("cargo:rustc-env=SPECHY_EXE_BYTES={exe_bytes}");

    let mut parts = version.split(|c: char| !c.is_ascii_digit()).filter_map(|p| p.parse::<u16>().ok());
    let (a, b, c) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    let icon = root.join("../src-tauri/icons/icon.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    let esc = |p: &Path| p.display().to_string().replace('\\', "\\\\");
    let rc = format!(
        r#"#pragma code_page(65001)
1 ICON "{icon}"
1 24 "{manifest}"
1 VERSIONINFO
FILEVERSION {a},{b},{c},0
PRODUCTVERSION {a},{b},{c},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "CompanyName", "Remo"
      VALUE "FileDescription", "Spechy Setup"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "Spechy-Setup"
      VALUE "LegalCopyright", "Copyright (c) 2026 Remo"
      VALUE "OriginalFilename", "Spechy-Setup.exe"
      VALUE "ProductName", "Spechy"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        icon = esc(&icon),
        manifest = esc(&root.join("assets/setup.manifest")),
    );
    let rc_path = out.join("setup.rc");
    fs::write(&rc_path, rc).unwrap();
    embed_resource::compile(&rc_path, embed_resource::NONE).manifest_required().unwrap();
}
