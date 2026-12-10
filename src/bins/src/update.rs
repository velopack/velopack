#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(dead_code)]

#[macro_use]
extern crate log;

#[cfg(target_os = "windows")]
use anyhow::Context;
use anyhow::{anyhow, bail, Result};
use clap::{arg, value_parser, ArgAction, ArgMatches, Command};
use std::ffi::OsString;
use std::{env, path::PathBuf};
use velopack::locator::{auto_locate_app_manifest, LocationContext};
use velopack::logging::*;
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
    #[cfg(target_os = "windows")]
    let cmd = cmd.subcommand(Command::new("prepare")
        .about("Prepare an authenticated full package while the application is running")
        .arg(arg!(--package <FILE> "Full package to prepare").required(true).value_parser(value_parser!(PathBuf)))
        .arg(arg!(--sha256 <DIGEST> "Independently authenticated full-package SHA-256").required(true).value_parser(value_parser!(String)))
    );
    cmd
}

#[cfg(target_os = "windows")]
fn try_parse_command_line_matches<T: Into<OsString>>(input_args: Vec<T>) -> Result<ArgMatches> {
    // Split the arguments manually to handle the legacy `--flag=value` syntax
    // Also, replace `--processStartAndWait` with `--processStart --wait`
    let mut args = Vec::new();
    let mut preserve = false;
    let mut first = true;
    for arg in input_args.into_iter().map(Into::into) {
        if preserve || first {
            args.push(arg);
            first = false;
        } else if arg == "--" {
            args.push(arg);
            preserve = true;
        } else if arg.to_str().is_some_and(|s| s.eq_ignore_ascii_case("--processStartAndWait")) {
            args.push("--processStart".into());
            args.push("--wait".into());
        } else if arg.to_str().is_some_and(|s| s.to_ascii_lowercase().starts_with("--processstartandwait=")) {
            let mut split_arg = arg.to_str().expect("checked above").splitn(2, '=');
            split_arg.next(); // Skip the `--processStartAndWait` part
            args.push("--processStart".into());
            args.push("--wait".into());
            if let Some(rest) = split_arg.next() {
                args.push(rest.into());
            }
        } else if arg.to_str().is_some_and(|s| s.to_ascii_lowercase().starts_with("--processstart=")) {
            let mut split_arg = arg.to_str().expect("checked above").splitn(2, '=');
            split_arg.next(); // Skip the `--processStart` part
            args.push("--processStart".into());
            if let Some(rest) = split_arg.next() {
                args.push(rest.into());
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
    let matches = try_parse_command_line_matches(env::args_os().collect())?;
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
    let desired_log_file = log_file.cloned().unwrap_or_else(|| default_logfile_path(&location_context));
    init_logging("update", Some(&desired_log_file), true, verbose, None);

    // change working directory to the parent directory of the exe
    let mut containing_dir = env::current_exe()?;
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

    let result = match subcommand {
        #[cfg(target_os = "windows")]
        "uninstall" => uninstall(location_context, subcommand_matches).map_err(|e| anyhow!("Uninstall error: {}", e)),
        #[cfg(target_os = "windows")]
        "update-self" => update_self(location_context, subcommand_matches).map_err(|e| anyhow!("Update-self error: {}", e)),
        "start" => start(location_context, subcommand_matches).map_err(|e| anyhow!("Start error: {}", e)),
        "apply" => apply(location_context, subcommand_matches).map_err(|e| anyhow!("Apply error: {}", e)),
        #[cfg(target_os = "windows")]
        "prepare" => prepare(location_context, subcommand_matches).map_err(|e| anyhow!("Prepare error: {}", e)),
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

    let temp_dir = match auto_locate_app_manifest(LocationContext::IAmUpdateExe) {
        Ok(locator) => locator.get_temp_dir_rand16(),
        Err(_) => {
            let mut temp_dir = std::env::temp_dir();
            let rand = shared::random_string(16);
            temp_dir.push("velopack_".to_owned() + &rand);
            temp_dir
        }
    };

    let result = commands::delta(old_file.unwrap(), deltas, &temp_dir, output_file.unwrap());
    let _ = remove_dir_all::remove_dir_all(temp_dir);

    if let Err(e) = result {
        bail!("Delta error: {}", e);
    }
    Ok(())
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

fn apply(context: LocationContext, matches: &ArgMatches) -> Result<()> {
    let (wait, restart, package, exe_args) = get_apply_args(matches);
    info!("Command: Apply");
    info!("    Restart: {:?}", restart);
    info!("    Wait: {:?}", wait);
    info!("    Package: {:?}", package);
    info!("    Exe Args: {:?}", exe_args);

    #[cfg(target_os = "windows")]
    commands::prepared_update::recover_from_context(&context)?;
    let locator = auto_locate_app_manifest(context)?;
    // Note: lock is NOT acquired here. It's acquired inside apply_package_impl
    // AFTER the self-elevation check, to avoid deadlock when the non-elevated
    // parent spawns an elevated child (both would try to lock the same file).
    let _ = commands::apply(&locator, restart, wait, package, exe_args, commands::HookRunMode::All)?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn prepare(context: LocationContext, matches: &ArgMatches) -> Result<()> {
    let (root, packages) = match context {
        LocationContext::FromSpecifiedRootDir(root, packages) => (root, packages),
        _ => bail!("Background preparation requires an explicit installation root"),
    };
    if packages.as_ref().is_some_and(|path| path != &root.join("packages")) {
        bail!("Background preparation requires the default packages directory");
    }
    let package = matches.get_one::<PathBuf>("package").context("Missing package")?;
    let digest = matches.get_one::<String>("sha256").context("Missing package digest")?;
    info!("Command: Prepare");
    info!("    Package: {:?}", package);
    commands::prepared_update::prepare(&root, package, digest)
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

    commands::start(wait, context, exe_name, exe_args, legacy_args)
}

#[cfg(target_os = "windows")]
fn uninstall(context: LocationContext, _matches: &ArgMatches) -> Result<()> {
    info!("Command: Uninstall");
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
fn test_start_preserves_non_unicode_os_arguments() {
    use std::os::windows::ffi::OsStringExt;

    let argument = OsString::from_wide(&[b'a' as u16, 0xd800, b'b' as u16]);
    let matches = try_parse_command_line_matches(vec![
        OsString::from("Update.exe"),
        OsString::from("start"),
        OsString::from("--"),
        argument.clone(),
        OsString::from("quoted value"),
    ])
    .unwrap();
    let (_, executable, legacy, args) = get_start_args(matches.subcommand_matches("start").unwrap());
    assert!(executable.is_none());
    assert!(legacy.is_none());
    assert_eq!(args, Some(vec![argument, OsString::from("quoted value")]));
}

#[cfg(target_os = "windows")]
#[test]
fn test_prepare_requires_private_packages_and_leaves_current_unchanged() {
    let root = tempfile::tempdir().unwrap();
    let current = root.path().join("current");
    std::fs::create_dir(&current).unwrap();
    let canary = current.join("app.exe");
    std::fs::write(&canary, b"unchanged").unwrap();
    let matches = try_parse_command_line_matches(vec!["Update.exe", "prepare", "--package", "example.nupkg", "--sha256", "untrusted"]).unwrap();
    let error = prepare(
        LocationContext::FromSpecifiedRootDir(root.path().to_owned(), None),
        matches.subcommand_matches("prepare").unwrap(),
    )
    .unwrap_err();
    assert!(!error.to_string().contains("using legacy apply"));
    assert_eq!(std::fs::read(canary).unwrap(), b"unchanged");
    assert!(!root.path().join("packages").exists());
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
