#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(dead_code)]

#[macro_use]
extern crate log;

use anyhow::{anyhow, bail, Result};
use clap::{arg, value_parser, ArgAction, ArgMatches, Command};
use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use velopack::locator::{auto_locate_app_manifest, LocationContext};
use velopack::logging::*;
use velopack::scratch::ScratchDir;
use velopack::store;
use velopack_bins::{shared::OperationWait, *};

// Lets the x86/x64 build start on Windows 7 (see src/win7-shims).
#[cfg(windows)]
velopack_win7_shims::link_win7_shims!();

#[rustfmt::skip]
fn root_command() -> Command {
    let cmd = Command::new("Update")
    .version(env!("NGBV_VERSION"))
    .about(format!("Velopack Updater ({}) manages packages and installs updates.\nhttps://velopack.io", env!("NGBV_VERSION")))
    .subcommand(Command::new("apply")
        .about("Applies a staged / prepared update, installing prerequisite runtimes if necessary")
        .arg(arg!(--norestart "Do not restart the application after the update"))
        .arg(arg!(-w --wait "Wait for the parent process to terminate before applying the update").hide(true))
        .arg(arg!(--waitPid <PID> "Wait for the specified process to terminate before applying the update").value_parser(value_parser!(u32)))
        .arg(arg!(-p --package <FILE> "Update package to apply").value_parser(value_parser!(PathBuf)))
        .arg(arg!([EXE_ARGS] "Arguments to pass to the started executable. Must be preceded by '--'.").required(false).last(true).num_args(0..).value_parser(value_parser!(OsString)))
    )
    .subcommand(Command::new("start")
        .about("Starts the currently installed version of the application")
        .arg(arg!(-a --args <ARGS> "Legacy args format").aliases(vec!["processStartArgs", "process-start-args"]).hide(true).allow_hyphen_values(true).num_args(1).value_parser(value_parser!(OsString)))
        .arg(arg!(-w --wait "Wait for the parent process to terminate before starting the application").hide(true))
        .arg(arg!(--waitPid <PID> "Wait for the specified process to terminate before applying the update").value_parser(value_parser!(u32)))
        .arg(arg!([EXE_NAME] "The optional name of the binary to execute").value_parser(value_parser!(OsString)))
        .arg(arg!([EXE_ARGS] "Arguments to pass to the started executable. Must be preceded by '--'.").required(false).last(true).num_args(0..).value_parser(value_parser!(OsString)))
        .long_flag_aliases(vec!["processStart", "processStartAndWait"])
    )
    .subcommand(Command::new("assemble")
        .about("Assembles a staged update from local files and downloaded chunks")
        .hide(true)
        .arg(arg!(--staged <DIR> "The staged update directory").value_parser(value_parser!(PathBuf)))
        .arg(arg!(--parentPid <PID> "Exit as soon as the specified process exits").value_parser(value_parser!(u32)))
    )
    .subcommand(Command::new("apply-staged")
        .about("Applies a staged update that was assembled by a previous download")
        .arg(arg!(--staged <DIR> "The staged update directory").value_parser(value_parser!(PathBuf)))
        .arg(arg!(--norestart "Do not restart the application after the update"))
        .arg(arg!(-w --wait "Wait for the parent process to terminate before applying the update").hide(true))
        .arg(arg!(--waitPid <PID> "Wait for the specified process to terminate before applying the update").value_parser(value_parser!(u32)))
        .arg(arg!(--elevatedChild "Internal: this process is the elevated child of apply-staged").hide(true))
        .arg(arg!([EXE_ARGS] "Arguments to pass to the started executable. Must be preceded by '--'.").required(false).last(true).num_args(0..).value_parser(value_parser!(OsString)))
    )
    .subcommand(Command::new("stage")
        .about("Builds the new version of the app in its prepared directory, from installed files and downloaded data")
        .hide(true)
        .arg(arg!(--parentPid <PID> "Exit as soon as the specified process exits").value_parser(value_parser!(u32)))
        .arg(arg!(--whole "Build from the whole package instead of ranges of it"))
    )
    .subcommand(Command::new("apply-prepared")
        .about("Applies an update that a download prepared")
        .arg(arg!(--id <ID> "The id of the prepared update"))
        .arg(arg!(--norestart "Do not restart the application after the update"))
        .arg(arg!(--waitPid <PID> "Wait for the specified process to terminate before applying the update").value_parser(value_parser!(u32)))
        .arg(arg!(--elevatedChild "Internal: this process is the elevated child of apply-prepared").hide(true))
        .arg(arg!(--from <DIR> "Internal: the prepared directory to take the update from").hide(true).value_parser(value_parser!(PathBuf)))
        .arg(arg!(--filesSha <HEX> "Internal: the checksum of the file list of the update").hide(true))
        .arg(arg!(--baseStamp <STAMP> "Internal: the stamp of the app the update is for").hide(true))
        .arg(arg!(--parentPid <PID> "Internal: the process that started this one").hide(true).value_parser(value_parser!(u32)))
        .arg(arg!([EXE_ARGS] "Arguments to pass to the started executable. Must be preceded by '--'.").required(false).last(true).num_args(0..).value_parser(value_parser!(OsString)))
    )
    .subcommand(Command::new("sweep")
        .about("Removes the updates and temporary files that nobody needs any more")
        .hide(true)
        .arg(arg!(--elevatedChild "Internal: repair the app in --rootDir, started elevated by another command").hide(true))
    )
    .subcommand(Command::new("patch")
        .about("Applies a series of delta bundles to a base file")
        .arg(arg!(--old <FILE> "Base / old file to apply the patch to").required(true).value_parser(value_parser!(PathBuf)))
        .arg(arg!(--delta <FILE> "The delta bundle to apply to the base package").required(true).action(ArgAction::Append).value_parser(value_parser!(PathBuf)))
        .arg(arg!(--output <FILE> "The file to create with the patch applied").required(true).value_parser(value_parser!(PathBuf)))
    )
    .arg(arg!(--verbose "Print debug messages to console / log").global(true))
    .arg(arg!(-s --silent "Don't show any prompts / dialogs").global(true))
    .arg(arg!(--rootDir <PATH> "Override the default locator root directory").alias("root").global(true).value_parser(value_parser!(PathBuf)))
    .arg(arg!(--packageDir <PATH> "Override the default packages directory").global(true).value_parser(value_parser!(PathBuf)))
    .arg(arg!(--storeDir <PATH> "Override the default Velopack directory of this user").global(true).value_parser(value_parser!(PathBuf)))
    .arg(arg!(-l --log <PATH> "Override the default log file location").global(true).value_parser(value_parser!(PathBuf)))
        // Legacy arguments should not be fully removed if it's possible to keep them
        // Reason being is clap.ignore_errors(true) is not 100%, and sometimes old args can trip things up.
    .arg(arg!(--forceLatest "Legacy argument").hide(true).global(true))
    .arg(arg!(-r --restart "Legacy argument").hide(true).global(true))
    .arg(arg!(--nocolor "Legacy argument").hide(true).global(true))
    .ignore_errors(true)
    .disable_help_subcommand(true)
    .flatten_help(true);

    #[cfg(target_os = "windows")]
    let cmd = cmd.subcommand(Command::new("uninstall")
        .about("Remove all app shortcuts, files, and registry entries.")
        .long_flag_alias("uninstall")
    );

    #[cfg(target_os = "windows")]
    let cmd = cmd.subcommand(Command::new("update-self")
        .about("Copy the currently executing Update.exe into the default location.")
        .long_flag_alias("updateSelf")
        .hide(true)
    );
    cmd
}

#[cfg(target_os = "windows")]
fn try_parse_command_line_matches(input_args: Vec<String>) -> Result<ArgMatches> {
    // Split the arguments manually to handle the legacy `--flag=value` syntax
    // Also, replace `--processStartAndWait` with `--processStart --wait`
    let mut args = Vec::new();
    let mut preserve = false;
    let mut first = true;
    for arg in input_args {
        if preserve || first {
            args.push(arg);
            first = false;
        } else if arg == "--" {
            args.push("--".to_string());
            preserve = true;
        } else if arg.eq_ignore_ascii_case("--processStartAndWait") {
            args.push("--processStart".to_string());
            args.push("--wait".to_string());
        } else if arg.to_ascii_lowercase().starts_with("--processstartandwait=") {
            let mut split_arg = arg.splitn(2, '=');
            split_arg.next(); // Skip the `--processStartAndWait` part
            args.push("--processStart".to_string());
            args.push("--wait".to_string());
            if let Some(rest) = split_arg.next() {
                args.push(rest.to_string());
            }
        } else if arg.to_ascii_lowercase().starts_with("--processstart=") {
            let mut split_arg = arg.splitn(2, '=');
            split_arg.next(); // Skip the `--processStart` part
            args.push("--processStart".to_string());
            if let Some(rest) = split_arg.next() {
                args.push(rest.to_string());
            }
        } else {
            args.push(arg);
        }
    }
    Ok(root_command().try_get_matches_from(&args)?)
}

fn get_flag_or_false(matches: &ArgMatches, id: &str) -> bool {
    // matches.get_flag throws when used with ignore_errors when any unknown arg is encountered and the flag is not present
    matches.try_get_one::<bool>(id).unwrap_or(None).map(|x| x.to_owned()).unwrap_or(false)
}

fn get_op_wait(matches: &ArgMatches) -> shared::OperationWait {
    let wait_for_parent = get_flag_or_false(matches, "wait");
    let wait_pid = matches.try_get_one::<u32>("waitPid").unwrap_or(None).map(|v| v.to_owned());
    if let Some(pid) = wait_pid {
        shared::OperationWait::WaitPid(pid)
    } else if wait_for_parent {
        shared::OperationWait::WaitParent
    } else {
        shared::OperationWait::NoWait
    }
}

fn main() {
    #[cfg(windows)]
    windows::mitigate::pre_main_sideload_mitigation();
    #[cfg(windows)]
    windows::splash::init_dpi_awareness();

    let result = dialogs::XDialogBuilder::new().run_result(real_main);
    std::process::exit(if result.is_ok() { 0 } else { 1 });
}

fn real_main() -> Result<()> {
    dialogs::init();
    shared::init_dialog_icon();
    if let Err(e) = main_inner() {
        // The command parser uses `ignore_errors(true)` so that unknown / legacy arguments don't
        // abort the updater. A side effect is that clap no longer prints --help / --version itself;
        // those requests arrive here as an error which we must render manually. Unlike Setup,
        // Update.exe runs unattended, so we never surface a dialog for genuine errors.
        if let Some(clap_err) = e.downcast_ref::<clap::Error>() {
            use clap::error::ErrorKind;
            if matches!(
                clap_err.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand | ErrorKind::DisplayVersion
            ) {
                println!("{clap_err}");
                return Ok(());
            }
        }
        error!("An error has occurred: {:?}", e);
        return Err(e);
    }
    Ok(())
}

fn main_inner() -> Result<()> {
    #[cfg(windows)]
    let matches = try_parse_command_line_matches(env::args().collect())?;
    #[cfg(unix)]
    let matches = root_command().try_get_matches()?;

    let silent = get_flag_or_false(&matches, "silent");
    dialogs::set_silent(silent);
    if !silent {
        dialogs::set_dialog_timeout(Some(std::time::Duration::from_secs(300)));
    }

    let root_dir = matches.get_one::<PathBuf>("rootDir");
    let package_dir = matches.get_one::<PathBuf>("packageDir").cloned();
    let location_context = if let Some(root) = root_dir {
        LocationContext::FromSpecifiedRootDir(root.clone(), package_dir)
    } else {
        LocationContext::IAmUpdateExe
    };

    let verbose = get_flag_or_false(&matches, "verbose");
    let log_file = matches.get_one("log");
    let desired_log_file = log_file.cloned().unwrap_or(default_logfile_path(&location_context));
    init_logging("update", Some(&desired_log_file), true, verbose, None);

    // change working directory to the parent directory of the exe
    let mut containing_dir = velopack::misc::simplify_verbatim_path(env::current_exe()?);
    containing_dir.pop();
    env::set_current_dir(containing_dir)?;

    info!("--");
    info!("Starting Velopack Updater ({})", env!("NGBV_VERSION"));
    info!("    Location: {:?}", env::current_exe()?);
    info!("    CWD: {:?}", env::current_dir()?);
    info!("    Verbose: {}", verbose);
    info!("    Silent: {}", silent);
    info!("    Root Directory: {:?}", root_dir);
    info!("    Log File: {:?}", desired_log_file);
    info!("    Context: {:?}", location_context);

    let (subcommand, subcommand_matches) = matches
        .subcommand()
        .ok_or_else(|| anyhow!("No known subcommand was used. Try `--help` for more information."))?;

    let elevation_flags = commands::ElevationFlags {
        silent,
        verbose,
        log: log_file.cloned(),
        elevated_child: false,
    };

    let result = match subcommand {
        "assemble" => assemble(location_context, subcommand_matches),
        "apply-staged" => apply_staged(location_context, subcommand_matches, &elevation_flags).map_err(|e| anyhow!("Apply-staged error: {}", e)),
        "stage" => stage(location_context, &matches, subcommand_matches).map_err(|e| anyhow!("Stage error: {}", e)),
        "apply-prepared" => apply_prepared(&matches, subcommand_matches).map_err(|e| anyhow!("Apply-prepared error: {:#}", e)),
        "sweep" => sweep(&matches, subcommand_matches).map_err(|e| anyhow!("Sweep error: {:#}", e)),
        #[cfg(target_os = "windows")]
        "uninstall" => uninstall(location_context, subcommand_matches).map_err(|e| anyhow!("Uninstall error: {}", e)),
        #[cfg(target_os = "windows")]
        "update-self" => update_self(location_context, subcommand_matches).map_err(|e| anyhow!("Update-self error: {}", e)),
        "start" => start(location_context, subcommand_matches).map_err(|e| anyhow!("Start error: {}", e)),
        "apply" => apply(location_context, &matches, subcommand_matches).map_err(|e| anyhow!("Apply error: {:#}", e)),
        "patch" => patch(location_context, subcommand_matches).map_err(|e| anyhow!("Patch error: {}", e)),
        _ => bail!("Unknown subcommand '{subcommand}'. Try `--help` for more information."),
    };

    if let Err(e) = result {
        error!("{}", e);
        return Err(e);
    }

    Ok(())
}

fn patch(_context: LocationContext, matches: &ArgMatches) -> Result<()> {
    let old_file = matches.get_one::<PathBuf>("old");
    let deltas: Vec<&PathBuf> = matches.get_many::<PathBuf>("delta").unwrap_or_default().collect();
    let output_file = matches.get_one::<PathBuf>("output");

    info!("Command: Patch");
    info!("    Old File: {:?}", old_file);
    info!("    Delta Files: {:?}", deltas);
    info!("    Output File: {:?}", output_file);

    if old_file.is_none() || deltas.is_empty() || output_file.is_none() {
        bail!("Missing required arguments. Please provide --old, --delta, and --output.");
    }

    let scratch = ScratchDir::create_in(&store::default_store_dir()?.join("tmp"))?;
    commands::delta(old_file.unwrap(), deltas, scratch.path(), output_file.unwrap()).map_err(|e| anyhow!("Delta error: {}", e))
}

fn get_exe_args(matches: &ArgMatches) -> Option<Vec<OsString>> {
    matches.get_many::<OsString>("EXE_ARGS").map(|v| v.map(|f| f.to_os_string()).collect())
}

fn get_apply_args(matches: &ArgMatches) -> (OperationWait, bool, Option<&PathBuf>, Option<Vec<OsString>>) {
    let restart = !get_flag_or_false(matches, "norestart");
    let package = matches.get_one::<PathBuf>("package");
    let exe_args = get_exe_args(matches);
    let wait = get_op_wait(matches);
    (wait, restart, package, exe_args)
}

fn apply(context: LocationContext, matches: &ArgMatches, sub_matches: &ArgMatches) -> Result<()> {
    let (wait, restart, package, exe_args) = get_apply_args(sub_matches);
    info!("Command: Apply");
    info!("    Restart: {:?}", restart);
    info!("    Wait: {:?}", wait);
    info!("    Package: {:?}", package);
    info!("    Exe Args: {:?}", exe_args);

    recover_before(&context);
    let locator = auto_locate_app_manifest(context)?;
    let mut package = package.cloned();
    if package.is_none() {
        let pending = get_store_dir(matches).ok().and_then(|store| {
            let (id, _) = store::find_pending(&store, &commands::root_of(&locator))?;
            Some((store, id))
        });
        if let Some((store, id)) = pending {
            return commands::apply_prepared(&store, &locator, &id, shared::is_elevated(), wait, restart, exe_args);
        }
        // where an old library keeps its packages, which is never the store
        let packages_dir = matches.get_one::<PathBuf>("packageDir").cloned();
        #[cfg(windows)]
        let packages_dir = packages_dir.or_else(|| Some(locator.get_root_dir().join("packages")));
        #[cfg(unix)]
        let packages_dir = packages_dir.or_else(|| Some(commands::old_packages_places(&locator.get_manifest_id()).pop()?.join("packages")));
        package = packages_dir
            .and_then(|dir| velopack::locator::find_latest_full_package(&dir))
            .map(|found| found.0);
    }
    commands::apply(&locator, restart, wait, package.as_ref(), exe_args, commands::HookRunMode::All)?;
    Ok(())
}

/// Repairs the app that `context` is about after a swap that was interrupted, before a command looks for the app:
/// such a swap leaves none.
fn recover_before(context: &LocationContext) {
    let root = match context {
        LocationContext::FromSpecifiedRootDir(root, _) => Some(root.clone()),
        // on Windows the updater is in the root, elsewhere it is a part of the app itself
        _ if cfg!(windows) => env::current_exe().ok().and_then(|exe| exe.parent().map(PathBuf::from)),
        _ => None,
    };
    if let Some(Err(e)) = root.map(|root| recover(None, &root)) {
        warn!("Failed to repair the app: {:#}", e);
    }
}

/// Repairs the app at `root` after a swap that was interrupted. On Windows an elevated process does it, after the
/// consent of the user, when this user may not write the root.
fn recover(store: Option<&Path>, root: &Path) -> Result<()> {
    let recovered = prepared::recover::recover(store, root, prepared::recover::SWAP_LOCK_WAIT);
    #[cfg(windows)]
    if recovered.as_ref().is_err_and(shared::is_error_permission_denied) && !shared::is_elevated() {
        return commands::apply_prepared_windows::recover_elevated(root);
    }
    recovered
}

fn get_assemble_args(matches: &ArgMatches) -> (Option<&PathBuf>, Option<u32>) {
    let staged = matches.get_one::<PathBuf>("staged");
    let parent_pid = matches.try_get_one::<u32>("parentPid").unwrap_or(None).copied();
    (staged, parent_pid)
}

fn assemble(context: LocationContext, matches: &ArgMatches) -> Result<()> {
    let (staged, parent_pid) = get_assemble_args(matches);
    info!("Command: Assemble");
    info!("    Staged: {:?}", staged);
    info!("    Parent Pid: {:?}", parent_pid);

    // The exit code is the protocol (0/2/3/4), so it is set here rather than through main's ok/err mapping.
    let code = commands::assemble_cli(context, staged.map(|p| p.as_path()), parent_pid);
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

fn get_apply_staged_args(matches: &ArgMatches) -> (OperationWait, bool, Option<&PathBuf>, Option<Vec<OsString>>) {
    let restart = !get_flag_or_false(matches, "norestart");
    let staged = matches.get_one::<PathBuf>("staged");
    let exe_args = get_exe_args(matches);
    let wait = get_op_wait(matches);
    (wait, restart, staged, exe_args)
}

fn apply_staged(context: LocationContext, matches: &ArgMatches, flags: &commands::ElevationFlags) -> Result<()> {
    let (wait, restart, staged, exe_args) = get_apply_staged_args(matches);
    info!("Command: Apply-staged");
    info!("    Restart: {:?}", restart);
    info!("    Wait: {:?}", wait);
    info!("    Staged: {:?}", staged);
    info!("    Exe Args: {:?}", exe_args);

    let staged = staged.ok_or_else(|| anyhow!("Missing required argument --staged."))?;
    let flags = commands::ElevationFlags {
        elevated_child: get_flag_or_false(matches, "elevatedChild"),
        ..flags.clone()
    };
    info!("    Elevated child: {:?}", flags.elevated_child);
    let locator = auto_locate_app_manifest(context)?;
    // The lock is acquired inside apply_staged_impl, after the self-elevation check (see `apply`).
    let _ = commands::apply_staged(&locator, staged, restart, wait, exe_args, commands::HookRunMode::All, &flags)?;
    Ok(())
}

/// The store this run works in: `--storeDir`, else the default one.
fn get_store_dir(matches: &ArgMatches) -> Result<PathBuf> {
    let store = match matches.get_one::<PathBuf>("storeDir") {
        Some(dir) => dir.clone(),
        None => store::default_store_dir()?,
    };
    store::check_owner(&store)?;
    Ok(store)
}

fn stage(context: LocationContext, matches: &ArgMatches, sub_matches: &ArgMatches) -> Result<()> {
    // the library takes an updater that does not begin with this line for one without the command
    println!("VPK:STAGE 1");
    let root = matches.get_one::<PathBuf>("rootDir");
    let parent_pid = sub_matches.try_get_one::<u32>("parentPid").unwrap_or(None);
    let whole = get_flag_or_false(sub_matches, "whole");
    info!("Command: Stage");
    info!("    Parent Pid: {:?}", parent_pid);
    info!("    Whole: {:?}", whole);

    let run = || -> Result<i32> {
        let (Some(root), Some(parent_pid)) = (root, parent_pid) else {
            bail!("Missing required arguments. Please provide --rootDir and --parentPid.")
        };
        let store = get_store_dir(matches)?;
        let app_id = auto_locate_app_manifest(context)?.get_manifest_id();
        Ok(commands::stage_command(&store, root, &app_id, *parent_pid, whole))
    };
    // the exit code tells the library how the run ended, so it is not left to main
    let code = run().unwrap_or_else(|e| commands::stage_failed(&e));
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

fn apply_prepared(matches: &ArgMatches, sub_matches: &ArgMatches) -> Result<()> {
    let root = matches.get_one::<PathBuf>("rootDir");
    let id = sub_matches.get_one::<String>("id");
    let restart = !get_flag_or_false(sub_matches, "norestart");
    let wait = get_op_wait(sub_matches);
    let exe_args = get_exe_args(sub_matches);
    let elevated_child = get_flag_or_false(sub_matches, "elevatedChild");
    info!("Command: Apply-prepared");
    info!("    Id: {:?}", id);
    info!("    Restart: {:?}", restart);
    info!("    Wait: {:?}", wait);
    info!("    Exe Args: {:?}", exe_args);
    info!("    Elevated child: {:?}", elevated_child);

    let (Some(root), Some(id)) = (root, id.filter(|id| store::is_id(id))) else {
        bail!("Missing required arguments. Please provide --rootDir and --id.")
    };
    if elevated_child {
        #[cfg(windows)]
        return apply_prepared_elevated_child(root, id, sub_matches);
        #[cfg(unix)]
        bail!("Only Windows has an elevated child of apply-prepared.");
    }
    let store = get_store_dir(matches)?;
    let root = store::resolve_root(root);
    // on macOS and Linux the folder of this binary is inside the app that is replaced
    if let Some(home) = prepared::dir::home(&root) {
        env::set_current_dir(home)?;
    }
    // before the app is located: an interrupted swap leaves none
    recover(Some(&store), &root)?;
    let locator = auto_locate_app_manifest(LocationContext::FromSpecifiedRootDir(root, None))?;
    commands::apply_prepared(&store, &locator, id, shared::is_elevated(), wait, restart, exe_args)
}

#[cfg(windows)]
fn apply_prepared_elevated_child(root: &Path, id: &str, matches: &ArgMatches) -> Result<()> {
    let from = matches.get_one::<PathBuf>("from");
    let files_sha = matches.get_one::<String>("filesSha");
    let base_stamp = matches.get_one::<String>("baseStamp");
    let parent_pid = matches.try_get_one::<u32>("parentPid").unwrap_or(None);
    let (Some(from), Some(files_sha), Some(base_stamp), Some(parent_pid)) = (from, files_sha, base_stamp, parent_pid) else {
        bail!("Missing required arguments. Please provide --from, --filesSha, --baseStamp and --parentPid.")
    };
    let update = commands::apply_prepared_windows::Prepared {
        root,
        id,
        from,
        files_sha,
        base_stamp,
    };
    commands::apply_prepared_windows::apply_elevated_child(&update, *parent_pid)
}

fn sweep(matches: &ArgMatches, sub_matches: &ArgMatches) -> Result<()> {
    let root = matches.get_one::<PathBuf>("rootDir");
    let elevated_child = get_flag_or_false(sub_matches, "elevatedChild");
    info!("Command: Sweep");
    info!("    Elevated child: {:?}", elevated_child);

    if elevated_child {
        let Some(root) = root else {
            bail!("Missing required argument --rootDir.")
        };
        return commands::sweep_elevated_child(root);
    }
    commands::sweep(&get_store_dir(matches)?, root.map(|root| root.as_path()))
}

fn get_start_args(matches: &ArgMatches) -> (OperationWait, Option<&OsString>, Option<&OsString>, Option<Vec<OsString>>) {
    let legacy_args = matches.get_one::<OsString>("args");
    let exe_name = matches.get_one::<OsString>("EXE_NAME");
    let exe_args = get_exe_args(matches);
    let wait = get_op_wait(matches);
    (wait, exe_name, legacy_args, exe_args)
}

fn start(context: LocationContext, matches: &ArgMatches) -> Result<()> {
    let (wait, exe_name, legacy_args, exe_args) = get_start_args(matches);

    info!("Command: Start");
    info!("    Wait: {:?}", wait);
    info!("    Exe Name: {:?}", exe_name);
    info!("    Exe Args: {:?}", exe_args);
    if legacy_args.is_some() {
        info!("    Legacy Args: {:?}", legacy_args);
        warn!("Legacy args format is deprecated and will be removed in a future release. Please update your application to use the new format.");
    }

    recover_before(&context);
    commands::start(wait, context, exe_name, exe_args, legacy_args)
}

#[cfg(target_os = "windows")]
fn uninstall(context: LocationContext, _matches: &ArgMatches) -> Result<()> {
    info!("Command: Uninstall");
    recover_before(&context);
    let locator = auto_locate_app_manifest(context)?;
    commands::uninstall(&locator, true)
}

#[cfg(target_os = "windows")]
fn update_self(context: LocationContext, _matches: &ArgMatches) -> Result<()> {
    info!("Command: Update Self");
    let my_path = env::current_exe()?;
    const RETRY_DELAY: i32 = 500;
    const RETRY_COUNT: i32 = 20;
    match auto_locate_app_manifest(context) {
        Ok(locator) => {
            let target_update_path = locator.get_update_path();
            if same_file::is_same_file(&target_update_path, &my_path)? {
                bail!("Update.exe is already in the default location. No need to update.");
            } else {
                info!("Copying Update.exe to the default location: {:?}", target_update_path);
                shared::retry_io_ex(|| std::fs::copy(&my_path, &target_update_path), RETRY_DELAY, RETRY_COUNT)?;
                info!("Update.exe copied successfully.");
            }
        }
        Err(e) => {
            warn!("Failed to initialise locator: {}", e);
            // search for an Update.exe in parent directories (at least 2 levels up)
            let mut current_dir = env::current_dir()?;
            let mut found = false;
            for _ in 0..2 {
                current_dir.pop();
                let target_update_path = current_dir.join("Update.exe");
                if target_update_path.exists() {
                    info!("Found Update.exe in parent directory: {:?}", target_update_path);
                    shared::retry_io_ex(|| std::fs::copy(&my_path, &target_update_path), RETRY_DELAY, RETRY_COUNT)?;
                    info!("Update.exe copied successfully.");
                    found = true;
                    break;
                }
            }
            if !found {
                bail!("Failed to locate Update.exe in parent directories, so it could not be updated.");
            }
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
#[test]
fn test_cli_parse_handles_equals_spaces() {
    let command = vec![
        "C:\\Some Path\\With = Spaces\\Update.exe",
        "apply",
        "--package",
        "C:\\Some Path\\With = Spaces\\Package.zip",
    ];
    let matches = try_parse_command_line_matches(command.iter().map(|s| s.to_string()).collect()).unwrap();
    let (wait, restart, package, exe_args) = get_apply_args(matches.subcommand_matches("apply").unwrap());

    assert_eq!(wait, OperationWait::NoWait);
    assert_eq!(restart, true);
    assert_eq!(package, Some(&PathBuf::from("C:\\Some Path\\With = Spaces\\Package.zip")));
    assert_eq!(exe_args, None);
}

#[cfg(target_os = "windows")]
#[test]
fn test_cli_handles_root_dir_at_end() {
    let command = vec![
        "C:\\Some Path\\With = Spaces\\Update.exe",
        "apply",
        "--package",
        "C:\\Package.zip",
        "--rootDir",
        "C:\\Some Path",
    ];
    let matches = try_parse_command_line_matches(command.iter().map(|s| s.to_string()).collect()).unwrap();
    let root = matches.get_one::<PathBuf>("rootDir");
    assert_eq!(root, Some(&PathBuf::from("C:\\Some Path")));
}

#[cfg(target_os = "windows")]
#[test]
fn test_cli_handles_root_alias() {
    let command = vec!["Update.exe", "apply", "--package", "C:\\Package.zip", "--root", "C:\\Some Path"];
    let matches = try_parse_command_line_matches(command.iter().map(|s| s.to_string()).collect()).unwrap();
    let root = matches.get_one::<PathBuf>("rootDir");
    assert_eq!(root, Some(&PathBuf::from("C:\\Some Path")));
}

#[cfg(target_os = "windows")]
#[test]
fn test_cli_handles_package_dir() {
    let command = vec![
        "Update.exe",
        "apply",
        "--package",
        "C:\\Package.zip",
        "--rootDir",
        "C:\\Root",
        "--packageDir",
        "C:\\Custom\\Packages",
    ];
    let matches = try_parse_command_line_matches(command.iter().map(|s| s.to_string()).collect()).unwrap();
    let root = matches.get_one::<PathBuf>("rootDir");
    let pkg_dir = matches.get_one::<PathBuf>("packageDir");
    assert_eq!(root, Some(&PathBuf::from("C:\\Root")));
    assert_eq!(pkg_dir, Some(&PathBuf::from("C:\\Custom\\Packages")));
}

#[cfg(target_os = "windows")]
#[test]
fn test_start_command_supports_legacy_commands() {
    let command = vec!["Update.exe", "--processStart=hello.exe"];
    let matches = try_parse_command_line_matches(command.iter().map(|s| s.to_string()).collect()).unwrap();
    let (wait_for_parent, exe_name, legacy_args, exe_args) = get_start_args(matches.subcommand_matches("start").unwrap());
    assert_eq!(wait_for_parent, OperationWait::NoWait);
    assert_eq!(exe_name, Some(&"hello.exe".into()));
    assert_eq!(legacy_args, None);
    assert_eq!(exe_args, None);

    let command = vec!["Update.exe", "--processStart", "hello.exe"];
    let matches = try_parse_command_line_matches(command.iter().map(|s| s.to_string()).collect()).unwrap();
    let (wait_for_parent, exe_name, legacy_args, exe_args) = get_start_args(matches.subcommand_matches("start").unwrap());
    assert_eq!(wait_for_parent, OperationWait::NoWait);
    assert_eq!(exe_name, Some(&"hello.exe".into()));
    assert_eq!(legacy_args, None);
    assert_eq!(exe_args, None);

    let command = vec!["Update.exe", "--processStartAndWait=hello.exe"];
    let matches = try_parse_command_line_matches(command.iter().map(|s| s.to_string()).collect()).unwrap();
    let (wait_for_parent, exe_name, legacy_args, exe_args) = get_start_args(matches.subcommand_matches("start").unwrap());
    assert_eq!(wait_for_parent, OperationWait::WaitParent);
    assert_eq!(exe_name, Some(&"hello.exe".into()));
    assert_eq!(legacy_args, None);
    assert_eq!(exe_args, None);

    let command = vec!["Update.exe", "--processStartAndWait=hello.exe", "--", "Foo=Bar"];
    let matches = try_parse_command_line_matches(command.iter().map(|s| s.to_string()).collect()).unwrap();
    let (wait_for_parent, exe_name, legacy_args, exe_args) = get_start_args(matches.subcommand_matches("start").unwrap());
    assert_eq!(wait_for_parent, OperationWait::WaitParent);
    assert_eq!(exe_name, Some(&"hello.exe".into()));
    assert_eq!(legacy_args, None);
    assert_eq!(exe_args, Some(vec!["Foo=Bar".into()]));

    let command = vec!["Update.exe", "--processStartAndWait", "hello.exe", "-a", "myarg"];
    let matches = try_parse_command_line_matches(command.iter().map(|s| s.to_string()).collect()).unwrap();
    let (wait_for_parent, exe_name, legacy_args, exe_args) = get_start_args(matches.subcommand_matches("start").unwrap());
    assert_eq!(wait_for_parent, OperationWait::WaitParent);
    assert_eq!(exe_name, Some(&"hello.exe".into()));
    assert_eq!(legacy_args, Some(&"myarg".into()));
    assert_eq!(exe_args, None);

    let command = vec!["Update.exe", "--processStartAndWait", "hello.exe", "-a", "myarg"];
    let matches = try_parse_command_line_matches(command.iter().map(|s| s.to_string()).collect()).unwrap();
    let (wait_for_parent, exe_name, legacy_args, exe_args) = get_start_args(matches.subcommand_matches("start").unwrap());
    assert_eq!(wait_for_parent, OperationWait::WaitParent);
    assert_eq!(exe_name, Some(&"hello.exe".into()));
    assert_eq!(legacy_args, Some(&"myarg".into()));
    assert_eq!(exe_args, None);

    let command = vec!["Update.exe", "--processStartAndWait", "hello.exe", "--processStartArgs", "myarg"];
    let matches = try_parse_command_line_matches(command.iter().map(|s| s.to_string()).collect()).unwrap();
    let (wait_for_parent, exe_name, legacy_args, exe_args) = get_start_args(matches.subcommand_matches("start").unwrap());
    assert_eq!(wait_for_parent, OperationWait::WaitParent);
    assert_eq!(exe_name, Some(&"hello.exe".into()));
    assert_eq!(legacy_args, Some(&"myarg".into()));
    assert_eq!(exe_args, None);

    let command = vec!["Update.exe", "--processStartAndWait", "hello.exe", "--process-start-args", "myarg"];
    let matches = try_parse_command_line_matches(command.iter().map(|s| s.to_string()).collect()).unwrap();
    let (wait_for_parent, exe_name, legacy_args, exe_args) = get_start_args(matches.subcommand_matches("start").unwrap());
    assert_eq!(wait_for_parent, OperationWait::WaitParent);
    assert_eq!(exe_name, Some(&"hello.exe".into()));
    assert_eq!(legacy_args, Some(&"myarg".into()));
    assert_eq!(exe_args, None);

    let command = vec!["Update.exe", "--processStartAndWait", "-a", "myarg"];
    let matches = try_parse_command_line_matches(command.iter().map(|s| s.to_string()).collect()).unwrap();
    let (wait_for_parent, exe_name, legacy_args, exe_args) = get_start_args(matches.subcommand_matches("start").unwrap());
    assert_eq!(wait_for_parent, OperationWait::WaitParent);
    assert_eq!(exe_name, None);
    assert_eq!(legacy_args, Some(&"myarg".into()));
    assert_eq!(exe_args, None);

    let command = vec!["Update.exe", "--processStartAndWait", "-a", "-- -c \" asda --aasd"];
    let matches = try_parse_command_line_matches(command.iter().map(|s| s.to_string()).collect()).unwrap();
    let (wait_for_parent, exe_name, legacy_args, exe_args) = get_start_args(matches.subcommand_matches("start").unwrap());
    assert_eq!(wait_for_parent, OperationWait::WaitParent);
    assert_eq!(exe_name, None);
    assert_eq!(legacy_args, Some(&"-- -c \" asda --aasd".into()));
    assert_eq!(exe_args, None);
}

#[test]
fn test_cli_parse_assemble_with_global_flags() {
    let command = vec![
        "Update.exe",
        "--silent",
        "assemble",
        "--staged",
        "C:\\App\\packages\\staged\\0123456789abcdef0123456789abcdef",
        "--parentPid",
        "4321",
        "--rootDir",
        "C:\\App",
        "--packageDir",
        "C:\\App\\packages",
    ];
    let matches = root_command().try_get_matches_from(command).unwrap();
    assert!(get_flag_or_false(&matches, "silent"));
    assert_eq!(matches.get_one::<PathBuf>("rootDir"), Some(&PathBuf::from("C:\\App")));
    assert_eq!(matches.get_one::<PathBuf>("packageDir"), Some(&PathBuf::from("C:\\App\\packages")));
    let (name, sub) = matches.subcommand().unwrap();
    assert_eq!(name, "assemble");
    let (staged, parent_pid) = get_assemble_args(sub);
    assert_eq!(
        staged,
        Some(&PathBuf::from("C:\\App\\packages\\staged\\0123456789abcdef0123456789abcdef"))
    );
    assert_eq!(parent_pid, Some(4321));

    // both arguments are validated by the handler, not by clap (ignore_errors)
    let matches = root_command()
        .try_get_matches_from(vec!["Update.exe", "assemble", "--staged", "C:\\x"])
        .unwrap();
    let (staged, parent_pid) = get_assemble_args(matches.subcommand_matches("assemble").unwrap());
    assert_eq!(staged, Some(&PathBuf::from("C:\\x")));
    assert_eq!(parent_pid, None);
}

#[test]
fn test_cli_parse_stage() {
    let command = vec![
        "Update.exe",
        "--silent",
        "stage",
        "--rootDir",
        "C:\\App",
        "--storeDir",
        "C:\\Store",
        "--parentPid",
        "4321",
        "--whole",
    ];
    let matches = root_command().try_get_matches_from(command).unwrap();
    assert!(get_flag_or_false(&matches, "silent"));
    assert_eq!(matches.get_one::<PathBuf>("rootDir"), Some(&PathBuf::from("C:\\App")));
    assert_eq!(matches.get_one::<PathBuf>("storeDir"), Some(&PathBuf::from("C:\\Store")));
    let (name, sub) = matches.subcommand().unwrap();
    assert_eq!(name, "stage");
    assert_eq!(sub.try_get_one::<u32>("parentPid").unwrap(), Some(&4321));
    assert!(get_flag_or_false(sub, "whole"));

    let matches = root_command()
        .try_get_matches_from(vec!["Update.exe", "stage", "--rootDir", "C:\\App"])
        .unwrap();
    let sub = matches.subcommand_matches("stage").unwrap();
    assert_eq!(matches.get_one::<PathBuf>("storeDir"), None);
    assert_eq!(sub.try_get_one::<u32>("parentPid").unwrap(), None);
    assert!(!get_flag_or_false(sub, "whole"));
}

#[test]
fn test_cli_parse_apply_prepared() {
    let id = "0123456789abcdef0123456789abcdef";
    let command = vec![
        "Update.exe",
        "apply-prepared",
        "--id",
        id,
        "--rootDir",
        "C:\\App",
        "--storeDir",
        "C:\\Store",
        "--waitPid",
        "77",
        "--norestart",
        "--silent",
        "--",
        "--restarted",
        "value",
    ];
    let matches = root_command().try_get_matches_from(command).unwrap();
    assert!(get_flag_or_false(&matches, "silent"));
    assert_eq!(matches.get_one::<PathBuf>("rootDir"), Some(&PathBuf::from("C:\\App")));
    assert_eq!(matches.get_one::<PathBuf>("storeDir"), Some(&PathBuf::from("C:\\Store")));
    let (name, sub) = matches.subcommand().unwrap();
    assert_eq!(name, "apply-prepared");
    assert_eq!(sub.get_one::<String>("id").map(String::as_str), Some(id));
    assert_eq!(get_op_wait(sub), OperationWait::WaitPid(77));
    assert!(get_flag_or_false(sub, "norestart"));
    assert!(!get_flag_or_false(sub, "elevatedChild"));
    assert_eq!(get_exe_args(sub), Some(vec!["--restarted".into(), "value".into()]));
}

/// The elevated child gets every path by argument, and no store.
#[cfg(windows)]
#[test]
fn test_cli_parse_what_the_elevated_child_is_started_with() {
    use commands::apply_prepared_windows::{elevated_child_args, Prepared};

    let from = PathBuf::from("C:\\Store\\areas\\.velopack-0123456789abcdef0123456789abcdef");
    let update = Prepared {
        root: Path::new("C:\\App"),
        id: "0123456789abcdef0123456789abcdef",
        from: &from,
        files_sha: "ABCDEF",
        base_stamp: "412:1766966400",
    };
    let mut command = vec![OsString::from("Update.exe")];
    command.extend(elevated_child_args(&update, 4321));
    let matches = root_command().try_get_matches_from(command).unwrap();
    assert_eq!(matches.get_one::<PathBuf>("rootDir"), Some(&PathBuf::from("C:\\App")));
    assert_eq!(matches.get_one::<PathBuf>("storeDir"), None);
    let sub = matches.subcommand_matches("apply-prepared").unwrap();
    assert!(get_flag_or_false(sub, "elevatedChild"));
    assert!(get_flag_or_false(sub, "norestart"));
    assert_eq!(sub.get_one::<String>("id").map(String::as_str), Some(update.id));
    assert_eq!(sub.get_one::<PathBuf>("from"), Some(&from));
    assert_eq!(sub.get_one::<String>("filesSha").map(String::as_str), Some("ABCDEF"));
    assert_eq!(sub.get_one::<String>("baseStamp").map(String::as_str), Some("412:1766966400"));
    assert_eq!(sub.try_get_one::<u32>("parentPid").unwrap(), Some(&4321));
    assert_eq!(get_op_wait(sub), OperationWait::NoWait);
}

#[test]
fn test_cli_parse_sweep() {
    let command = vec!["Update.exe", "sweep", "--storeDir", "C:\\Store", "--rootDir", "C:\\App"];
    let matches = root_command().try_get_matches_from(command).unwrap();
    assert_eq!(matches.get_one::<PathBuf>("rootDir"), Some(&PathBuf::from("C:\\App")));
    assert_eq!(matches.get_one::<PathBuf>("storeDir"), Some(&PathBuf::from("C:\\Store")));
    let (name, sub) = matches.subcommand().unwrap();
    assert_eq!(name, "sweep");
    assert!(!get_flag_or_false(sub, "elevatedChild"));

    // a sweep of the store alone, and the elevated repair of one root
    let matches = root_command()
        .try_get_matches_from(vec!["Update.exe", "sweep", "--storeDir", "C:\\Store"])
        .unwrap();
    assert_eq!(matches.get_one::<PathBuf>("rootDir"), None);
    let matches = root_command()
        .try_get_matches_from(vec!["Update.exe", "sweep", "--elevatedChild", "--rootDir", "C:\\App"])
        .unwrap();
    assert_eq!(matches.get_one::<PathBuf>("storeDir"), None);
    assert!(get_flag_or_false(matches.subcommand_matches("sweep").unwrap(), "elevatedChild"));
}

#[test]
fn test_cli_parse_apply_staged_with_forwarded_flags() {
    let command = vec![
        "Update.exe",
        "apply-staged",
        "--staged",
        "C:\\App\\packages\\staged\\abc",
        "--waitPid",
        "77",
        "--norestart",
        "--silent",
        "--verbose",
        "--log",
        "C:\\logs\\update.log",
        "--rootDir",
        "C:\\App",
        "--",
        "--restarted",
        "value",
    ];
    let matches = root_command().try_get_matches_from(command).unwrap();
    assert!(get_flag_or_false(&matches, "silent"));
    assert!(get_flag_or_false(&matches, "verbose"));
    assert_eq!(matches.get_one::<PathBuf>("log"), Some(&PathBuf::from("C:\\logs\\update.log")));
    assert_eq!(matches.get_one::<PathBuf>("rootDir"), Some(&PathBuf::from("C:\\App")));
    let (wait, restart, staged, exe_args) = get_apply_staged_args(matches.subcommand_matches("apply-staged").unwrap());
    assert_eq!(wait, OperationWait::WaitPid(77));
    assert!(!restart);
    assert_eq!(staged, Some(&PathBuf::from("C:\\App\\packages\\staged\\abc")));
    assert_eq!(exe_args, Some(vec!["--restarted".into(), "value".into()]));

    let flags = commands::ElevationFlags {
        silent: true,
        verbose: true,
        log: Some(PathBuf::from("C:\\logs\\update.log")),
        elevated_child: false,
    };
    let forwarded: Vec<OsString> = vec!["--silent".into(), "--verbose".into(), "--log".into(), "C:\\logs\\update.log".into()];
    assert_eq!(flags.to_args(), forwarded);
    assert!(!get_flag_or_false(matches.subcommand_matches("apply-staged").unwrap(), "elevatedChild"));

    let command = vec!["Update.exe", "apply-staged", "--staged", "C:\\x", "--elevatedChild", "--norestart"];
    let matches = root_command().try_get_matches_from(command).unwrap();
    assert!(get_flag_or_false(matches.subcommand_matches("apply-staged").unwrap(), "elevatedChild"));

    let command = vec!["Update.exe", "apply-staged", "--staged", "C:\\x", "--wait"];
    let matches = root_command().try_get_matches_from(command).unwrap();
    let (wait, restart, _, exe_args) = get_apply_staged_args(matches.subcommand_matches("apply-staged").unwrap());
    assert_eq!(wait, OperationWait::WaitParent);
    assert!(restart);
    assert_eq!(exe_args, None);
}
