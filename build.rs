//! Cargo build script: select the native IBM i PASE linker configuration.
//!
//! Runs on the build host before Rust compiles the application. Cargo passes
//! the target triple, OS, architecture, pointer width and feature variables.
//! The script checks these at build time; it does not connect to Db2.
use std::{env, path::PathBuf};

/// Validate the target, locate the IBM-provided library archive, and instruct
/// Cargo to link -ldb400. The no-default-features build deliberately skips
/// native linkage so non-IBM-i machines can run portable tests.
fn main() {
    println!("cargo:rerun-if-env-changed=DB2_LIBDIR");

    // Portable unit tests deliberately do not link the real database library.
    if env::var_os("CARGO_FEATURE_NATIVE").is_none() {
        return;
    }

    // Cargo's TARGET and CARGO_CFG_TARGET_* describe the compilation target,
    // not necessarily the OS of the machine executing this build script.
    let target = env::var("TARGET").unwrap_or_default();
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let width = env::var("CARGO_CFG_TARGET_POINTER_WIDTH").unwrap_or_default();

    // IBM's native PASE SDK reports powerpc64-ibm-os400-pase / os400.
    // Retain support for AIX-targeting SDKs when used on IBM i PASE.
    if !matches!((target.as_str(), os.as_str()),
        ("powerpc64-ibm-os400-pase", "os400") | ("powerpc64-ibm-aix", "aix"))
        || arch != "powerpc64" || width != "64"
    {
        panic!("Native libdb400 requires 64-bit IBM i PASE. Found TARGET={target:?}, OS={os:?}, ARCH={arch:?}, WIDTH={width:?}. Expected powerpc64-ibm-os400-pase/os400 or powerpc64-ibm-aix/aix. For portable Rust tests use cargo test --no-default-features.");
    }

    // DB2_LIBDIR overrides the directory, not the archive filename. Check
    // early so a missing runtime development library produces a useful error.
    let dir = PathBuf::from(env::var_os("DB2_LIBDIR")
        .unwrap_or_else(|| "/QOpenSys/usr/lib".into()));
    let archive = dir.join("libdb400.a");
    assert!(archive.is_file(), "Native Db2 library not found at {}. Set DB2_LIBDIR to the directory containing libdb400.a.", archive.display());

    // AIX/PASE shared libraries can be distributed as archive files (.a).
    // Rust passes the equivalent of -L<directory> -ldb400 to the native linker.
    // No C files, header generation, C compiler or C bridge object are involved.
    println!("cargo:rustc-link-search=native={}", dir.display());
    println!("cargo:rustc-link-lib=dylib=db400");
}
