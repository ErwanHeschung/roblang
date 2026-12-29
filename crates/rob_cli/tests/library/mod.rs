//! The library of LLVM, which the compiler written in Rob uses.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

/// The value of `LIBRARY_PATH` with which the linker finds `LLVM-18`. `folder` is for this test.
pub(crate) fn path(folder: &Path) -> OsString {
    let mut folders = Vec::new();
    // Without it, LLVM is where the system has its libraries.
    if let Some(prefix) = env::var_os("LLVM_SYS_181_PREFIX") {
        let from = PathBuf::from(prefix).join("lib");
        // It has another name on Windows.
        if cfg!(windows) {
            let folder = folder.join("llvm");
            fs::create_dir_all(&folder).unwrap();
            fs::copy(from.join("LLVM-C.lib"), folder.join("libLLVM-18.a")).unwrap();
            folders.push(folder);
        }
        folders.push(from);
    }
    if let Some(others) = env::var_os("LIBRARY_PATH") {
        folders.extend(env::split_paths(&others));
    }
    env::join_paths(folders).unwrap()
}
