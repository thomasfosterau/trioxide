//! Profile-guided builds: a first binary counts which code runs while a command exercises it, and
//! the second one is laid out and inlined for that.

use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash as _, Hasher as _},
    path::{Path, PathBuf},
    process::Command,
};

use trioxide_wasm::{
    BuildError,
    toolchain::{self, Probe},
};

use crate::workspace::{self, io};

/// The environment variable that tells the command where the program is.
const PROGRAM: &str = "TRIOXIDE_PROGRAM";

/// The counters are part of the profile's file from the start, so they are there however the
/// program ends: servers are usually killed. That excludes profiles of values, which are written
/// at the end.
const LLVM_ARGS: [&str; 2] = [
    "-Cllvm-args=-runtime-counter-relocation",
    "-Cllvm-args=-disable-vp",
];

/// Builds the program that is staged in `staging` with counters, runs `command` in a shell, and
/// returns the flags for `rustc` that use what was counted.
pub(crate) fn train(staging: &Path, command: &str) -> Result<Vec<String>, BuildError> {
    let profdata = profdata(staging)?;
    let training = staging.join("training");
    let profiles = training.join("profiles");
    if training.exists() {
        std::fs::remove_dir_all(&training).map_err(|e| io(&training, &e))?;
    }
    std::fs::create_dir_all(&profiles).map_err(|e| io(&profiles, &e))?;

    // Build scripts are instrumented too, so what they count goes elsewhere.
    let unused = training.join("unused");
    let mut flags = vec![format!("-Cprofile-generate={}", unused.display())];
    flags.extend(LLVM_ARGS.map(str::to_owned));
    // In a target directory of its own, so that neither build replaces the other's.
    let target = staging.join("target-training");
    workspace::cargo(
        staging,
        &target,
        &flags,
        &["build", "--release", "-p", "app"],
    )?;

    let status = shell(command)
        .env(PROGRAM, crate::build::binary(&target))
        .env("LLVM_PROFILE_FILE", profiles.join("%c%p.profraw"))
        .status()
        .map_err(|e| failed(command, &e.to_string()))?;
    if !status.success() {
        return Err(failed(command, &format!("the training failed ({status})")));
    }
    if std::fs::read_dir(&profiles).is_ok_and(|mut files| files.next().is_none()) {
        return Err(failed(
            command,
            &format!("the training didn't run the program, whose path is in ${PROGRAM}"),
        ));
    }

    let merged = training.join("merged.profdata");
    let output = Command::new(&profdata)
        .args(["merge", "-o"])
        .args([&merged, &profiles])
        .output()
        .map_err(|e| io(&profdata, &e))?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        return Err(failed(&profdata.display().to_string(), message.trim()));
    }
    // cargo builds again when the flags change, not when the file does.
    let contents = std::fs::read(&merged).map_err(|e| io(&merged, &e))?;
    let mut hasher = DefaultHasher::new();
    contents.hash(&mut hasher);
    let named = training.join(format!("{:016x}.profdata", hasher.finish()));
    std::fs::rename(&merged, &named).map_err(|e| io(&named, &e))?;
    Ok(vec![
        format!("-Cprofile-use={}", named.display()),
        LLVM_ARGS[1].to_owned(),
    ])
}

/// `llvm-profdata` of the Rust toolchain: the profile's format changes with LLVM's version.
fn profdata(staging: &Path) -> Result<PathBuf, BuildError> {
    let probe = Probe {
        path: None,
        cwd: Some(staging.to_path_buf()),
    };
    let rustc = toolchain::rustc(&probe).map_err(BuildError::ToolchainUnavailable)?;
    let name = format!("llvm-profdata{}", std::env::consts::EXE_SUFFIX);
    let targets = std::fs::read_dir(rustc.sysroot.join("lib/rustlib")).into_iter();
    targets
        .flatten()
        .flatten()
        .map(|target| target.path().join("bin").join(&name))
        .find(|path| path.is_file())
        .ok_or_else(|| {
            BuildError::ToolchainUnavailable(
                "training needs `llvm-profdata`: run `rustup component add llvm-tools`".into(),
            )
        })
}

fn shell(command: &str) -> Command {
    let (shell, flag) = if cfg!(windows) {
        ("cmd", "/C")
    } else {
        ("sh", "-c")
    };
    let mut shell = Command::new(shell);
    shell.args([flag, command]);
    shell
}

fn failed(what: &str, message: &str) -> BuildError {
    BuildError::Io {
        path: what.to_owned(),
        message: message.to_owned(),
    }
}
