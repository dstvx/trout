use std::process::Command;

fn report(renderer: Option<&str>) -> std::process::Output {
    let mut app = Command::new(env!("CARGO_BIN_EXE_trout"));
    app.env_remove("WAYLAND_DISPLAY")
        .env_remove("XDG_RUNTIME_DIR");
    if let Some(name) = renderer {
        app.args(["--renderer", name]);
    }
    app.arg("--features").output().unwrap()
}

#[test]
fn renderer_selection_requires_no_display() {
    let default = report(None);
    assert!(default.status.success());
    let selected = if cfg!(feature = "compact-shm") {
        "composite"
    } else {
        "shm"
    };
    assert_eq!(default.stdout, report(Some(selected)).stdout);
    for (name, available) in [
        ("shm", true),
        ("composite", cfg!(feature = "compact-shm")),
        ("vulkan", false),
        ("hybrid", false),
        ("invalid", false),
    ] {
        let output = report(Some(name));
        assert_eq!(output.status.success(), available);
        if available {
            let features = String::from_utf8(output.stdout).unwrap();
            assert!(features.lines().any(|v| v == format!("renderer={name}")));
        } else {
            assert!(
                String::from_utf8(output.stderr)
                    .unwrap()
                    .contains("unavailable renderer")
            );
        }
    }
}

#[cfg(feature = "compact-shm")]
#[test]
#[ignore = "requires a Wayland compositor with viewporter and subsurfaces"]
fn shrinking_child_refreshes_parent_before_commit() {
    // Wait for the compositor to configure the window. Use enough lines to
    // scroll every old row out of the live grid before shrinking the child.
    let script = r#"
        sleep .2
        printf '\033[?25l'
        i=0
        while [ "$i" -lt 200 ]; do
            printf '\033[31m%080d\033[m\n' "$i"
            i=$((i+1))
        done
        sleep .25
        i=0
        while [ "$i" -lt 200 ]; do
            printf '%08d π café Ω пример\n' "$i"
            i=$((i+1))
        done
        sleep .25
        exit 23
    "#;
    let out = Command::new(env!("CARGO_BIN_EXE_trout"))
        .env("WAYLAND_DEBUG", "client")
        .args(["--renderer", "shm", "--", "/bin/sh", "-c", script])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(23));
    // Never dump the trace, which can contain live keyboard events.
    let trace = String::from_utf8_lossy(&out.stderr);
    let mut requests = trace.lines().filter(|line| line.contains("->"));
    // A resize must reattach the parent pixel before setting the new
    // viewport. A viewport-only commit left the initial tile on dstwm.
    let mut attached = false;
    let mut destinations = 0;
    for request in requests.clone() {
        if request.contains(".attach(wl_buffer") {
            attached = true;
        } else if request.contains(".set_destination(") {
            assert!(attached, "viewport resized without attaching its pixel");
            destinations += 1;
        } else if request.contains(".commit()") {
            attached = false;
        }
    }
    assert!(destinations > 0);
    assert!(requests.any(|line| line.contains(".get_subsurface(")));
    assert!(requests.any(|line| line.contains(".set_position(0, 0)")));
    assert!(requests.any(|line| line.contains(".attach(wl_buffer")));
    // Synchronized child followed by parent.
    assert!(requests.any(|line| line.contains(".commit()")));
    assert!(requests.any(|line| line.contains(".commit()")));
}

#[cfg(all(feature = "compact-shm", feature = "images"))]
#[test]
#[ignore = "requires a 32x10 or larger Wayland window with subsurfaces and viewporter at scale 1"]
fn composite_uploads_source_pixels_then_detaches() {
    let script = r#"
        sleep .2
        printf '\033[?25l\033_Ga=T,q=2,i=1,C=1,f=24,s=2,v=1,c=32,r=10;/wAAAP8A\033\\'
        sleep .25
        printf '\033_Ga=d,d=A\033\\'
        sleep .25
    "#;
    let out = Command::new(env!("CARGO_BIN_EXE_trout"))
        .env("WAYLAND_DEBUG", "client")
        .args(["--renderer", "composite", "--", "/bin/sh", "-c", script])
        .output()
        .unwrap();
    assert!(out.status.success());
    let trace = String::from_utf8_lossy(&out.stderr);
    let mut requests = trace.lines().filter(|line| line.contains("->"));
    assert!(
        requests.any(|line| line.contains(".create_buffer(") && line.ends_with(", 0, 2, 1, 8, 0)"))
    );
    assert!(requests.any(|line| line.contains(".set_destination(")));
    assert!(requests.any(|line| line.contains(".attach(nil, 0, 0)")));
}

#[test]
fn cli_rejects_invalid_appearance_before_connecting() {
    let invoke = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_trout"))
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("XDG_RUNTIME_DIR")
            .env_remove("TROUT_DIAGNOSTICS")
            .args(args)
            .output()
            .unwrap()
    };
    for (flag, value, message) in [
        ("--padding", "129", "0..128"),
        ("--line-spacing", "33", "0..32"),
        ("--cursor", "dot", "expected block"),
        ("--cursor-color", "#ffaa", "RRGGBB"),
        ("--selection-bg", "gggggg", "RRGGBB"),
        ("--text-filter", "none", "soft|crisp"),
        ("--app-id", "", "application ID"),
        ("--drawer", "50,0", "PERCENT,LEFT,RIGHT"),
    ] {
        let out = invoke(&[flag, value, "--version"]);
        assert_eq!(out.status.code(), Some(1), "{flag}");
        assert!(out.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(message),
            "{flag}"
        );
    }
    for cursor in ["beam", "block", "underline", "outline"] {
        let out = invoke(&[
            "--padding",
            "128",
            "--line-spacing",
            "32",
            "--cursor",
            cursor,
            "--scrollbar",
            "off",
            "--selection-fg",
            "#123456",
            "--selection-bg",
            "ffffff",
            "--cursor-color",
            "00bbff",
            "--text-filter",
            "crisp",
            "--app-id",
            "trout-test",
            "--version",
        ]);
        assert!(out.status.success());
        assert_eq!(
            out.stdout,
            concat!("trout ", env!("CARGO_PKG_VERSION"), "\n").as_bytes()
        );
    }
}

#[cfg(feature = "images")]
#[test]
fn png_preview_rejects_invalid_data_before_emitting_graphics() {
    let preview = |file| {
        Command::new(env!("CARGO_BIN_EXE_trout"))
            .args(["--icat", file])
            .output()
            .unwrap()
    };
    let invalid = preview("Cargo.toml");
    assert_eq!(invalid.status.code(), Some(1));
    assert!(invalid.stdout.is_empty());
    let png = preview("packaging/trout.png");
    assert!(png.status.success());
    assert!(png.stdout.starts_with(b"\x1b_Ga=T,f=100,t=d,q=2,"));
    assert!(png.stdout.ends_with(b"\x1b\\\r\n"));
}
