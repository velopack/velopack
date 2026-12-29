use anyhow::Result;
use simplelog::*;
use std::{env, fs, fs::OpenOptions, io::Write, process};
use velopack::{locator, sources, UpdateCheck, UpdateManager, UpdateOptions, VelopackApp};

// Lets the x86/x64 build start on Windows 7 (see src/win7-shims).
#[cfg(windows)]
velopack_win7_shims::link_win7_shims!();

fn main() -> Result<()> {
    let _ = TermLogger::init(LevelFilter::Info, Config::default(), TerminalMode::Stderr, ColorChoice::Never);
    let args: Vec<String> = env::args().skip(1).collect();

    // Log args to args.txt BEFORE VelopackApp::run(), which may exit on fast hooks.
    // Existing Windows tests depend on this file being written during install hooks.
    if !args.is_empty() {
        let line = args.join(" ") + "\n";
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open("args.txt") {
            let _ = file.write_all(line.as_bytes());
        }
    }

    let should_auto_update = args.iter().any(|a| a.eq_ignore_ascii_case("--autoupdate"));

    VelopackApp::build().set_auto_apply_on_startup(should_auto_update).run();

    if should_auto_update {
        process::exit(-1);
    }

    if args.len() == 1 && args[0] == "version" {
        match locator::auto_locate_app_manifest(locator::LocationContext::FromCurrentExe) {
            Ok(loc) => println!("{}", loc.get_manifest_version_full_string()),
            Err(_) => println!("unknown_version"),
        }
        return Ok(());
    }

    if args.len() == 1 && args[0] == "test" {
        let exe_dir = env::current_exe()?.parent().unwrap().to_path_buf();
        let path = exe_dir.join("test_string.txt");
        match fs::read_to_string(&path) {
            Ok(s) => println!("{}", s.trim()),
            Err(_) => println!("no_test_string"),
        }
        return Ok(());
    }

    if args.len() == 2 && args[0] == "https" {
        println!("{}", velopack::download::download_url_as_string(&args[1], None)?.trim());
        return Ok(());
    }

    if args.len() == 2 || args.len() == 3 {
        // a third argument is the channel to update from, whose newest version can be lower than the installed one
        let channel = args.get(2).cloned();
        let create_manager = || {
            let options = UpdateOptions {
                AllowVersionDowngrade: channel.is_some(),
                ExplicitChannel: channel.clone(),
            };
            UpdateManager::new(sources::AutoSource::new(&args[1]), Some(options), None)
        };

        if args[0] == "check" {
            match create_manager()?.check_for_updates()? {
                UpdateCheck::UpdateAvailable(info) => {
                    println!("update: {}", info.TargetFullRelease.Version);
                }
                _ => println!("no updates"),
            }
            return Ok(());
        }

        if args[0] == "download" {
            let um = create_manager()?;
            match um.check_for_updates()? {
                UpdateCheck::UpdateAvailable(info) => {
                    um.download_updates(&info, None)?;
                }
                _ => {
                    println!("no updates");
                    process::exit(-1);
                }
            }
            return Ok(());
        }

        if args[0] == "apply" {
            let um = create_manager()?;
            // only an update to a higher version is ever pending, another one has to be named
            let update = match channel {
                None => um.get_update_pending_restart(),
                Some(_) => match um.check_for_updates()? {
                    UpdateCheck::UpdateAvailable(info) => Some(info.TargetFullRelease),
                    _ => None,
                },
            };
            match update {
                Some(asset) => {
                    println!("applying...");
                    um.apply_updates_and_restart_with_args(&asset, vec!["test", "args !!"])?;
                }
                None => {
                    println!("not pending restart");
                    process::exit(-1);
                }
            }
            return Ok(());
        }
    }

    Ok(())
}
