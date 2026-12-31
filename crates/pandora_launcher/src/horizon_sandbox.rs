//! Invoked by Horizon after it prepares a game. Wrap the existing command
//! (including any user wrapper) so the native game and every JVM it spawns
//! inherit the same restrictions. Never retry an unsuccessful spawn directly.
use std::{
    ffi::OsString,
    io::{self, Error},
    path::{Path, PathBuf},
    sync::Arc,
};

use command::{PandoraCommand, PandoraSandbox, PandoraStdioWriteMode};

/// Among the names of the variables when the game is to be kept off the network.
const NO_NETWORK: &str = "!network";

pub fn run(mut words: impl Iterator<Item = OsString>) -> io::Result<i32> {
    let keys = words
        .next()
        .and_then(|v| v.into_string().ok())
        .ok_or_else(|| Error::other("Missing environment list."))?;
    let keys = keys.strip_prefix("vars:").ok_or_else(|| Error::other("Invalid environment list."))?;
    let program = words.next().ok_or_else(|| Error::other("No game command."))?;
    let args: Vec<_> = words.collect();
    let home = std::env::current_dir()?;
    let instance = std::env::var_os("INST_DIR").map(PathBuf::from);
    if instance.as_deref() != Some(&home)
        || std::env::var_os("INST_ID").is_none_or(|id| id == "horizon")
        || home.parent().is_none()
        || home.join("instances").is_dir()
    {
        return Err(Error::other("Select an instance with its own game directory."));
    }
    let scratch = tempfile::Builder::new().prefix("pandora-horizon-").tempdir()?;
    let mut sandbox = PandoraSandbox {
        allow_read: Vec::new(),
        allow_write: vec![home.clone().into()],
        sandbox_dir: scratch.path().into(),
        is_jvm: false,
        private_tmp: true,
        grant_network_access: !keys.split(',').any(|name| name == NO_NETWORK),
    };

    // The original client may follow another wrapper. Only grant its binary
    // and prepared resources, never the surrounding launcher directory.
    let game = std::iter::once(&program).chain(&args).collect::<Vec<_>>();
    let client = game
        .windows(3)
        .find(|w| Path::new(w[0]).ends_with("horizon-client") && w[1] == "--resources")
        .ok_or_else(|| Error::other("Expected the Horizon client and its resources."))?;
    let binary = Path::new(client[0]);
    let resources = Path::new(client[2]);
    if !binary.is_absolute()
        || !binary.is_file()
        || !resources.is_absolute()
        || !resources.join("horizon-resources.json").is_file()
    {
        return Err(Error::other("Missing Horizon game files."));
    }
    sandbox.allow_read.extend([Arc::from(binary), Arc::from(resources)]);
    // Horizon hands its game a single-use file outside the instance. Keep
    // the grant to that exact file. Never expose other accounts or sessions.
    if let Some(pair) = args.windows(2).find(|pair| pair[0] == "--session-file") {
        let file = Path::new(&pair[1]);
        if !file.is_absolute()
            || !file.parent().is_some_and(|p| p.ends_with("sessions"))
            || !file.symlink_metadata()?.is_file()
        {
            return Err(Error::other("Invalid Horizon launch file."));
        }
        sandbox.allow_read.push(file.into());
    }
    let dirs = directories::BaseDirs::new().ok_or_else(|| Error::other("Missing home directory."))?;
    for name in ["horizon-120", "horizon-121", "horizon-1710"] {
        let cache = dirs.home_dir().join(".cache").join(name);
        if cache.is_dir() && !cache.is_symlink() {
            sandbox.allow_read.push(cache.into());
        }
    }
    for key in ["HORIZON_JAVA_HOME", "HORIZON_1710_JAVA_HOME", "JAVA_HOME"] {
        if let Some(root) = std::env::var_os(key).map(PathBuf::from)
            && root.is_absolute()
            && root.join("release").is_file()
            && root.join("bin/java").is_file()
        {
            sandbox.allow_read.push(root.into());
        }
    }
    let mut command = PandoraCommand::new(program);
    command.current_dir(&home);
    command.stdin(PandoraStdioWriteMode::Inherit);
    for arg in args {
        command.arg(arg);
    }
    // Keep the sandbox's normal environment filter. Add Horizon's game
    // settings and the variable names explicitly selected by this instance.
    for key in [
        "INST_DIR",
        "INST_MC_DIR",
        "INST_ID",
        "INST_NAME",
        "HORIZON_HOME",
        "HORIZON_JAVA_HOME",
        "HORIZON_1710_JAVA_HOME",
        "JAVA_HOME",
        "HORIZON_MORE_SPRITE_ARRAYS",
        "HORIZON_ACQUIRE_FENCE",
        "HORIZON_TELEMETRY_URL",
        "HORIZON_NO_AI",
        "PIPEWIRE_PROPS",
        "DRI_PRIME",
        "__NV_PRIME_RENDER_OFFLOAD",
        "__GLX_VENDOR_LIBRARY_NAME",
        "__VK_LAYER_NV_optimus",
    ]
    .into_iter()
    .chain(keys.split(',').filter(|k| !k.is_empty() && *k != NO_NETWORK))
    {
        if let Some(value) = std::env::var_os(key) {
            command.env(key.to_owned(), value);
        }
    }
    let runtime = tokio::runtime::Builder::new_current_thread().build()?;
    let child = runtime.block_on(command.spawn_sandboxed(sandbox))?;
    Ok(child.process.wait()?.code().unwrap_or(1))
}
