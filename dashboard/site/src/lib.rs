//! **The browser's half, made and embedded.** [`make`] builds a package of
//! this shape (a binary whose `main` calls `dash_ui::run`) for the browser;
//! [`embed`], in the program's `build.rs`, puts the files in the program.

use std::fmt::Write as _;
use std::path::Path;

/// **Puts the files of `folder` in `$OUT_DIR/site.rs`**, as the list
/// `dash_server::Site` holds: `Site(include!(concat!(env!("OUT_DIR"),
/// "/site.rs")))`. With no folder the list is empty, and the program says
/// that it has no browser half.
pub fn embed(folder: &str) {
    println!("cargo::rerun-if-changed={folder}");
    let mut list = String::from("&[");
    match std::fs::read_dir(folder) {
        Ok(files) => {
            for file in files.flatten() {
                let (Ok(path), name) = (file.path().canonicalize(), file.file_name()) else {
                    continue;
                };
                let _ = write!(list, "({name:?}, include_bytes!({path:?})),");
            }
        }
        Err(_) => println!(
            "cargo::warning={folder} is not made yet: the program will have no pages. \
             Run `cargo run --release -p dash-site` first"
        ),
    }
    list.push(']');
    let out = std::env::var("OUT_DIR").unwrap_or_default();
    if let Err(e) = std::fs::write(Path::new(&out).join("site.rs"), list) {
        println!("cargo::error=site.rs does not write: {e}");
    }
}

/// **Makes `<folder>/dist`** from the package `package` in `folder`.
#[cfg(feature = "make")]
pub fn make(folder: &Path, package: &str) -> Result<(), String> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    // Whole: cargo runs in the folder, and would read it from there.
    let folder = &folder
        .canonicalize()
        .map_err(|e| format!("{}: {e}", folder.display()))?;
    let target = folder.join("../target/web");
    let built = std::process::Command::new(cargo)
        .args(["build", "--profile", "web", "--target"])
        .args(["wasm32-unknown-unknown", "-p", package])
        .arg("--target-dir")
        .arg(&target)
        .current_dir(folder)
        .status()
        .map_err(|e| format!("cargo does not start: {e}"))?;
    if !built.success() {
        return Err(format!(
            "{package} does not build for the browser, which needs \
             `rustup target add wasm32-unknown-unknown`"
        ));
    }
    let dist = folder.join("dist");
    let wasm = target.join(format!("wasm32-unknown-unknown/web/{package}.wasm"));
    wasm_bindgen_cli_support::Bindgen::new()
        .input_path(wasm)
        .out_name("dashboard")
        .web(true)
        .and_then(|b| b.typescript(false).generate(&dist))
        .map_err(|e| format!("the bindings are not made: {e:#}"))?;
    std::fs::write(dist.join("index.html"), PAGE).map_err(|e| e.to_string())
}

/// The page that starts the half. The style comes with it (`dash_ui`).
#[cfg(feature = "make")]
const PAGE: &str = r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="dark light">
<title>Router dashboard</title>
<link rel="icon" href="data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16'><path d='M2 12l4-5 3 3 5-7' fill='none' stroke='%232a9d8f' stroke-width='2'/></svg>">
<style>html{background:#0e1116}@media(prefers-color-scheme:light){html{background:#f5f6f8}}</style>
</head>
<body>
<noscript>The dashboard needs scripts and WebAssembly.</noscript>
<script type="module">
import start from "./dashboard.js";
start({ module_or_path: "./dashboard_bg.wasm" }).catch(e => { document.body.textContent = "The dashboard did not start: " + e; });
</script>
</body>
</html>
"##;
