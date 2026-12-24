//! Compiles swift/Store.swift into a static library, for the architecture
//! and oldest macOS that cargo is building for.

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn output(command: &mut Command) -> String {
    let out = command.output().unwrap_or_else(|e| panic!("couldn't run {command:?}: {e}"));
    assert!(out.status.success(), "{command:?} failed:\n{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).expect("UTF-8 output").trim().to_string()
}

fn main() {
    println!("cargo::rerun-if-changed=swift/Store.swift");
    println!("cargo::rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
    println!("cargo::rerun-if-env-changed=DEVELOPER_DIR");
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        other => panic!("no Mac has a {other} processor"),
    };
    // StoreKit's Swift API starts at macOS 12, mscribe's oldest.
    let macos = env::var("MACOSX_DEPLOYMENT_TARGET").unwrap_or_else(|_| "12.0".into());
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let sdk = output(Command::new("xcrun").args(["--sdk", "macosx", "--show-sdk-path"]));
    let swiftc = output(Command::new("xcrun").args(["--find", "swiftc"]));
    output(
        Command::new(&swiftc)
            .args(["-emit-library", "-static", "-parse-as-library", "-O", "-warnings-as-errors"])
            .args(["-swift-version", "6", "-module-name", "MscribeStore"])
            .args(["-target", &format!("{arch}-apple-macosx{macos}"), "-sdk", &sdk])
            .arg("-module-cache-path")
            .arg(out.join("modules"))
            .arg("-o")
            .arg(out.join("libmscribe_store_swift.a"))
            .arg("swift/Store.swift"),
    );
    println!("cargo::rustc-link-search=native={}", out.display());
    println!("cargo::rustc-link-lib=static=mscribe_store_swift");
    println!("cargo::rustc-link-lib=framework=StoreKit");
    // The Swift runtime is part of macOS; these are where the linker finds
    // it, and the compiler's own compatibility pieces.
    println!("cargo::rustc-link-search=native={sdk}/usr/lib/swift");
    // This crate's tests, when built for macOS 11 (Rust's own oldest), look
    // for Swift's concurrency library by this path.
    println!("cargo::rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    let toolchain = PathBuf::from(&swiftc).parent().and_then(|bin| bin.parent().map(|p| p.to_path_buf())).unwrap();
    println!("cargo::rustc-link-search=native={}", toolchain.join("lib/swift/macosx").display());
}
