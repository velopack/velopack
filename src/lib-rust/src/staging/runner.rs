//! Runs the commands of the update binary that tell this library something or work in the background.

use crate::{Error, VelopackAsset};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What a run of the `stage` command told.
#[derive(Debug, Default)]
pub struct StageRun {
    /// 0: the update is ready. 3: what `needs` or `need_package` name has to be downloaded first. 2: the package
    /// cannot be used. Anything else: the run failed.
    pub exit_code: i32,
    /// The prepared directory of the update.
    pub area: Option<PathBuf>,
    /// The ranges of the package to download: offset and length.
    pub needs: Vec<(u64, u32)>,
    /// The whole package has to be downloaded.
    pub need_package: bool,
    /// Why the run failed.
    pub error: String,
}

/// A command of the update binary that shows no window and whose output does not go where the output of the app goes.
pub fn background_command(updater: &Path) -> Command {
    let mut command = Command::new(updater);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0);
    }
    command
}

/// Runs the `stage` command once: it builds the update to `asset` for the app at `root` as far as it can, from the
/// whole package if `whole`. `progress` gets the percentage that the run reports. Returns `None` for an update binary
/// that cannot be run or has no such command, because it is older than this library.
pub fn run_stage(
    updater: &Path,
    root: &Path,
    store: &Path,
    asset: &VelopackAsset,
    whole: bool,
    progress: &dyn Fn(i16),
) -> Result<Option<StageRun>, Error> {
    let mut command = background_command(updater);
    command.arg("stage").arg("--rootDir").arg(root).arg("--storeDir").arg(store);
    command.arg("--parentPid").arg(std::process::id().to_string());
    if whole {
        command.arg("--whole");
    }
    info!("Running {:?}", command);
    let mut child = match command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn() {
        Ok(child) => child,
        Err(e) => {
            warn!("The update binary '{}' cannot be run: {}", updater.display(), e);
            return Ok(None);
        }
    };
    let stdin = child.stdin.take().expect("the input of the command is a pipe");
    let stdout = child.stdout.take().expect("the output of the command is a pipe");
    // the log of the command goes to its output too
    let mut lines = BufReader::new(stdout)
        .lines()
        .map_while(Result::ok)
        .filter(|line| line.starts_with("VPK:"));

    // The command says first that it exists and only then reads the asset, which an older update binary never does.
    if lines.next().as_deref() != Some("VPK:STAGE 1") {
        drop(stdin);
        let status = child.wait()?;
        info!("The update binary has no stage command ({}).", status);
        return Ok(None);
    }
    // a command that ended without reading it says why in its output
    let _ = serde_json::to_writer(stdin, asset);

    let mut run = StageRun::default();
    for line in lines {
        let (name, value) = line.split_once(' ').unwrap_or((&line, ""));
        match name {
            "VPK:AREA" => run.area = Some(PathBuf::from(value)),
            "VPK:PROGRESS" => progress(value.parse().unwrap_or(0)),
            "VPK:NEED" => {
                let need = value
                    .split_once(' ')
                    .and_then(|(offset, length)| Some((offset.parse().ok()?, length.parse().ok()?)));
                run.needs
                    .push(need.ok_or_else(|| Error::Other(format!("The update binary asked for an invalid range: {}", line)))?);
            }
            "VPK:NEED-PACKAGE" => run.need_package = true,
            "VPK:ERROR" => run.error = value.to_owned(),
            _ => {}
        }
    }
    run.exit_code = child.wait()?.code().unwrap_or(1);
    Ok(Some(run))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_command_that_fails_before_it_reads_the_asset_says_why() {
        let tmp = tempfile::tempdir().unwrap();
        let updater = tmp.path().join("updater");
        fs::write(&updater, "#!/bin/sh\nexec 0<&-\necho 'VPK:STAGE 1'\necho 'VPK:ERROR no app'\nexit 4\n").unwrap();
        fs::set_permissions(&updater, fs::Permissions::from_mode(0o755)).unwrap();

        let run = run_stage(&updater, tmp.path(), tmp.path(), &VelopackAsset::default(), false, &|_| {});
        let run = run.unwrap().expect("the command exists");
        assert_eq!((run.exit_code, run.error.as_str()), (4, "no app"));
    }
}
