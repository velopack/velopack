//! What macOS and Linux run with more rights to replace an app that its user may not write. Each is one constant script.
//! The names that belong to an update are only ever its arguments, so no name can become a command.

use anyhow::{ensure, Context, Result};
use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::path::Path;
use std::process::Command;

/// `$1` is the folder of the app, `$2` the id of the update, `$3` the name of the AppImage. The new AppImage comes on the
/// standard input, so root opens no path that the user can change. The `find` line deletes what a killed run left, and
/// `rm` the prepared directory of the user, which is at the same place when the folder is one like `/tmp`. The trap
/// deletes an incomplete copy when the disk is full, for example.
pub const REPLACE_APPIMAGE: &str = r#"set -e; cd "$1"
find . -maxdepth 1 -name '.velopack-*' -user 0 -mtime +1 -exec rm -rf {} + || true
new="./.velopack-$2"; rm -rf "$new"; trap 'rm -f "$new"' EXIT
cat > "$new"; chmod 755 "$new"; sync; mv -f "$new" "./$3""#;

/// `$1` is the folder of the app, `$2` the id of the update, `$3` the name of the bundle, `$4` the new bundle. The `find`
/// line deletes what a killed run left, unless that holds the previous version of an app. An incomplete `new` of a run
/// with the same id goes first, because `mv` would move the new bundle into it. Between the last two moves the app is
/// missing: the trap puts the previous version back when the script ends there.
pub const REPLACE_BUNDLE: &str = r#"set -e; cd "$1"
find . -maxdepth 1 -name '.velopack-*' -user 0 -mtime +1 ! -exec test -e {}/old \; -exec rm -rf {} + || true
dir="./.velopack-$2"; mkdir -p "$dir"; trap '[ -e "./$3" ] || mv "$dir/old" "./$3"' EXIT
rm -rf "$dir/new"; mv "$4" "$dir/new"; mv "./$3" "$dir/old"; mv "$dir/new" "./$3"; rm -rf "$dir""#;

/// Runs its first argument, a script, as root with the other four as the arguments of the script.
pub const RUN_AS_ADMINISTRATOR: &str = r#"on run argv
    set theCommand to "set --"
    repeat with theName in rest of argv
        set theCommand to theCommand & " " & (quoted form of (contents of theName))
    end repeat
    do shell script (theCommand & linefeed & (item 1 of argv)) with administrator privileges
end run"#;

/// Whether an app that could not be replaced because of `error` can be replaced with more rights. The disk of the
/// store can be another one, and an update is there only because this user may not write the folder of the app.
pub fn is_needed(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(libc::EACCES | libc::EPERM | libc::EXDEV))
}

/// Replaces the AppImage at `root` with `new` as root, after a prompt of the system.
pub fn replace_appimage(root: &Path, id: &str, new: &Path) -> Result<()> {
    let mut command = Command::new("pkexec");
    command.args(["/bin/sh", "-c", REPLACE_APPIMAGE, "sh"]).args(names(root, id)?);
    // the file itself and not a pipe: that would end, as if the image were complete, when this process is killed
    command.stdin(File::open(new)?);
    run(command)
}

/// Replaces the bundle at `root` with `new` as root, after a prompt of the system.
pub fn replace_bundle(root: &Path, id: &str, new: &Path) -> Result<()> {
    let mut command = Command::new("/usr/bin/osascript");
    command.args(["-e", RUN_AS_ADMINISTRATOR, REPLACE_BUNDLE]).args(names(root, id)?).arg(new);
    run(command)
}

/// The first three arguments of both scripts.
fn names(root: &Path, id: &str) -> Result<[OsString; 3]> {
    let (folder, name) = root
        .parent()
        .zip(root.file_name())
        .with_context(|| format!("The root {root:?} has no folder."))?;
    Ok([folder.into(), id.into(), name.into()])
}

fn run(mut command: Command) -> Result<()> {
    info!("Running with more rights: {:?}", command);
    let output = command.output().with_context(|| format!("Failed to run {:?}", command.get_program()))?;
    ensure!(
        output.status.success(),
        "{:?} failed ({}): {}",
        command.get_program(),
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}
