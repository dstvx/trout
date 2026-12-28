use std::{env, path::PathBuf, process::Command};
fn main() {
    // Packed ELF relative relocations keep the product's loader tables small.
    // Opt-in for distribution and local builds targeting a compatible loader.
    println!("cargo:rerun-if-env-changed=TROUT_RELR");
    let relr = env::var("TROUT_RELR").unwrap_or_default();
    if relr == "lld" {
        println!("cargo:rustc-link-arg-bin=trout=--ld-path=ld.lld");
    }
    if matches!(relr.as_str(), "yes" | "lld") {
        println!("cargo:rustc-link-arg-bin=trout=-Wl,-z,pack-relative-relocs");
    }
    println!("cargo:rerun-if-env-changed=TROUT_STARTUP_ORDER");
    if let Ok(order) = env::var("TROUT_STARTUP_ORDER")
        && !order.is_empty()
    {
        assert!(!order.contains([',', '\n', '\r']));
        println!("cargo:rerun-if-changed={order}");
        println!("cargo:rustc-link-arg-bin=trout=-Wl,--symbol-ordering-file={order}");
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    #[cfg(feature = "width-pages")]
    width_pages(&out);
    xdg(&out, cfg!(feature = "compact-shm"));
}

// Only the protocol descriptors are generated C data. All dispatch lives in Rust.
fn xdg(out: &std::path::Path, crop: bool) {
    for var in [
        "CC",
        "CFLAGS",
        "WAYLAND_SCANNER",
        "WAYLAND_PROTOCOLS",
        "PKG_CONFIG",
    ] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    let dir = env::var_os("WAYLAND_PROTOCOLS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let result =
                Command::new(env::var_os("PKG_CONFIG").unwrap_or_else(|| "pkg-config".into()))
                    .args(["--variable=pkgdatadir", "wayland-protocols"])
                    .output()
                    .expect("need pkg-config");
            assert!(result.status.success(), "install wayland-protocols");
            PathBuf::from(String::from_utf8(result.stdout).unwrap().trim())
        });
    protocol(out, &dir.join("stable/xdg-shell/xdg-shell.xml"), "xdg");
    protocol(
        out,
        std::path::Path::new("protocols/wlr-layer-shell-unstable-v1.xml"),
        "layer",
    );
    if cfg!(feature = "desktop") {
        protocol(out, &dir.join("stable/tablet/tablet-v2.xml"), "tablet");
        protocol(
            out,
            &dir.join("staging/cursor-shape/cursor-shape-v1.xml"),
            "shape",
        );
    }
    if cfg!(feature = "dmabuf") {
        protocol(
            out,
            &dir.join("stable/linux-dmabuf/linux-dmabuf-v1.xml"),
            "dmabuf",
        );
    }
    if cfg!(feature = "metrics") {
        protocol(
            out,
            &dir.join("stable/presentation-time/presentation-time.xml"),
            "presentation",
        );
    }
    if cfg!(feature = "ime") {
        protocol(
            out,
            &dir.join("unstable/text-input/text-input-unstable-v3.xml"),
            "text_input",
        );
    }
    if cfg!(feature = "clipboard") {
        protocol(
            out,
            &dir.join("unstable/primary-selection/primary-selection-unstable-v1.xml"),
            "primary",
        );
    }
    if cfg!(feature = "fractional-scale") {
        protocol(
            out,
            &dir.join("staging/fractional-scale/fractional-scale-v1.xml"),
            "scale",
        );
    }
    if crop || cfg!(feature = "fractional-scale") {
        protocol(
            out,
            &dir.join("stable/viewporter/viewporter.xml"),
            "viewporter",
        );
    }
}
fn protocol(out: &std::path::Path, xml: &std::path::Path, name: &str) {
    println!("cargo:rerun-if-changed={}", xml.display());
    let source = out.join(format!("{name}.c"));
    let object = out.join(format!("{name}.o"));
    assert!(
        Command::new(env::var_os("WAYLAND_SCANNER").unwrap_or_else(|| "wayland-scanner".into()))
            .arg("private-code")
            .arg(xml)
            .arg(&source)
            .status()
            .expect("need wayland-scanner")
            .success()
    );
    assert!(
        Command::new(env::var_os("CC").unwrap_or_else(|| "cc".into()))
            .args(env::var("CFLAGS").unwrap_or_default().split_whitespace())
            .args(["-fPIC", "-c"])
            .arg(source)
            .arg("-o")
            .arg(&object)
            .status()
            .unwrap()
            .success()
    );
    println!("cargo:rustc-link-arg={}", object.display());
}

#[cfg(feature = "width-pages")]
fn width_pages(out: &std::path::Path) {
    use unicode_width::UnicodeWidthChar;
    let mut pages = Vec::<[u8; 64]>::new();
    let mut table = Vec::new();
    for high in 0..0x1100 {
        let mut page = [0; 64];
        for i in 0..256 {
            let width = char::from_u32(high * 256 + i)
                .and_then(|c| c.width())
                .unwrap_or(0);
            assert!(width <= 3);
            page[i as usize / 4] |= (width as u8) << (2 * (i % 4));
        }
        let ix = pages.iter().position(|p| p == &page).unwrap_or_else(|| {
            pages.push(page);
            pages.len() - 1
        });
        table.push(u8::try_from(ix).unwrap())
    }
    table.extend_from_slice(pages.as_flattened());
    std::fs::write(out.join("widths.bin"), table).unwrap();
}
