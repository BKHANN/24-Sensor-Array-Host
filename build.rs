// The portable Windows build needs no adjacent icons or run-time resource files.
use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    // Watch the directory so adding or removing local artwork also triggers a rebuild.
    println!("cargo:rerun-if-changed=assets");
    let assets = PathBuf::from("assets");
    let icon = assets.join("tubiao.ico").is_file();
    for (flag, present) in [
        ("app_icon", icon),
        ("sidebar_background", assets.join("sidebar.png").is_file()),
        ("settings_mark", assets.join("organization.png").is_file()),
        ("legacy_background", assets.join("image_bg.png").is_file()),
    ] {
        println!("cargo:rustc-check-cfg=cfg({flag})");
        if present {
            println!("cargo:rustc-cfg={flag}");
        }
    }
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("gnu")
    {
        return;
    }
    let dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let out = dir.join("serial24.o");
    // MinGW passes the input to cmd.exe's type command. Give it a bare
    // filename even when Cargo's output path has spaces or mixed separators.
    let resource_dir = if icon {
        let resource = fs::read_to_string(assets.join("serial24.rc")).unwrap();
        let local = dir.join("serial24.rc");
        fs::write(&local, format!("1 ICON \"tubiao.ico\"\n{resource}")).unwrap();
        for file in ["serial24.manifest", "tubiao.ico"] {
            fs::copy(assets.join(file), dir.join(file)).unwrap();
        }
        &dir
    } else {
        &assets
    };
    // The RC script is self-contained. Avoid the C compiler entirely.
    let input = if cfg!(windows) {
        "--preprocessor=type"
    } else {
        "--preprocessor=cat"
    };
    let status = Command::new(env::var_os("WINDRES").unwrap_or_else(|| "windres".into()))
        .current_dir(resource_dir)
        .args([input, "-i", "serial24.rc", "-O", "coff", "-o"])
        .arg(&out)
        .status()
        .expect("Windows GNU builds need windres in PATH");
    assert!(
        status.success() && fs::metadata(&out).is_ok(),
        "windres failed"
    );
    println!("cargo:rustc-link-arg-bin=serial24={}", out.display());
}
