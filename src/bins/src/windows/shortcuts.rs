use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use glob::glob;
use same_file::is_same_file;
use velopack::{locator::ShortcutLocationFlags, locator::VelopackLocator, wide_strings::*};
use windows::core::{Interface, GUID};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, StructuredStorage::InitPropVariantFromStringVector,
    StructuredStorage::PropVariantClear, StructuredStorage::PROPVARIANT, CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    STGM_READWRITE,
};
use windows::Win32::UI::Shell::{
    IShellItem, IShellLinkW, IStartMenuPinnedList, PropertiesSystem::IPropertyStore, SHCreateItemFromParsingName, ShellLink, StartMenuPin,
};

use crate::shared as util;
use crate::windows::known_path as known;

// https://github.com/vaginessa/PWAsForFirefox/blob/fba68dbcc7ca27b970dc5a278ebdad32e0ab3c83/native/src/integrations/implementation/windows.rs#L28

pub fn create_or_update_manifest_lnks(next_app: &VelopackLocator, previous_app: Option<&VelopackLocator>) {
    let next_app = next_app.clone();
    let previous_app = previous_app.cloned();
    unsafe {
        if let Err(e) = unsafe_run_delegate_in_com_context(move || {
            unsafe_update_app_manifest_lnks(&next_app, previous_app.as_ref());
            Ok(())
        }) {
            warn!("Failed to update shortcuts: {}", e);
        }
    }
}

pub fn remove_all_shortcuts_for_root_dir<P: AsRef<Path>>(root_dir: P) {
    let root_dir = root_dir.as_ref().to_owned().to_path_buf();
    unsafe {
        if let Err(e) = unsafe_run_delegate_in_com_context(move || {
            unsafe_remove_all_shortcuts_for_root_dir(&root_dir);
            Ok(())
        }) {
            warn!("Failed to remove shortcuts: {}", e);
        }
    }
}

#[inline]
unsafe fn create_instance<T: Interface>(clsid: &GUID) -> Result<T> {
    Ok(CoCreateInstance(clsid, None, CLSCTX_ALL)?)
}

fn get_shortcut_filename(app_id: &str, app_title: &str) -> String {
    let name = if app_title.is_empty() {
        app_id.to_owned()
    } else {
        app_title.to_owned()
    };
    name + ".lnk"
}

fn get_path_for_shortcut_location(app_id: &str, app_title: &str, app_author: &str, flag: ShortcutLocationFlags) -> Result<PathBuf> {
    let shortcut_file_name = get_shortcut_filename(app_id, app_title);
    match flag {
        ShortcutLocationFlags::DESKTOP => Ok(Path::new(&known::get_user_desktop()?).join(shortcut_file_name)),
        ShortcutLocationFlags::STARTUP => Ok(Path::new(&known::get_startup()?).join(shortcut_file_name)),
        ShortcutLocationFlags::START_MENU_ROOT => Ok(Path::new(&known::get_start_menu()?).join(shortcut_file_name)),
        ShortcutLocationFlags::START_MENU => {
            if app_author.is_empty() {
                warn!("No authors specified and START_MENU shortcut specified. Using START_MENU_ROOT instead.");
                Ok(Path::new(&known::get_start_menu()?).join(shortcut_file_name))
            } else {
                Ok(Path::new(&known::get_start_menu()?).join(app_author).join(shortcut_file_name))
            }
        }
        _ => bail!("Invalid shortcut location flag: {:?}", flag),
    }
}

unsafe fn unsafe_update_app_manifest_lnks(next_app: &VelopackLocator, previous_app: Option<&VelopackLocator>) {
    let next_locations = next_app.get_manifest_shortcut_locations();
    let prev_locations = previous_app
        .map(|a| a.get_manifest_shortcut_locations())
        .unwrap_or(ShortcutLocationFlags::NONE);

    info!(
        "Shortcut Previous Locations: {:?} ({:?})",
        prev_locations,
        previous_app.map(|a| a.get_manifest_version_full_string())
    );
    info!(
        "Shortcut Next Locations: {:?} ({:?})",
        next_locations,
        next_app.get_manifest_version_full_string()
    );

    // we must end with shortcuts which exist in the next app but not the previous app.
    // any shortcuts which exist in both are optional - they could have been deleted by the user,
    // and we do not want to re-create them.
    let mut new_locations = next_locations - prev_locations;

    if new_locations.contains(ShortcutLocationFlags::START_MENU_ROOT) && new_locations.contains(ShortcutLocationFlags::START_MENU) {
        // if both start menu locations are specified, we prefer ROOT.
        new_locations.remove(ShortcutLocationFlags::START_MENU);
    }
    let root_path = next_app.get_root_dir();
    let app_id = next_app.get_manifest_id();
    let app_title = next_app.get_manifest_title();
    let app_authors = next_app.get_manifest_authors();
    let app_model_id: Option<String> = next_app.get_manifest_shortcut_aumid();
    let app_main_exe = next_app.get_main_exe_path();
    let app_work_dir = next_app.get_current_bin_dir();

    info!("App Model ID: {:?}", app_model_id);
    let mut current_shortcuts = unsafe_get_shortcuts_for_root_dir(root_path);

    // update all existing shortcuts, verify target/workdir/aumid and icon is correct.
    info!("Will update all current shortcuts: {:?}", current_shortcuts);

    for (flag, lnk) in current_shortcuts.iter_mut() {
        let flag = flag.to_owned();
        info!("Updating existing shortcut '{:?}' ({:?}).", lnk.get_link_path(), flag);
        unsafe_refresh_existing_lnk(lnk, &app_main_exe, &app_work_dir, app_model_id.as_deref());

        // if there is a shortcut in start menu or root, we do not want to create a new one anywhere
        if flag == ShortcutLocationFlags::START_MENU_ROOT || flag == ShortcutLocationFlags::START_MENU {
            new_locations.remove(ShortcutLocationFlags::START_MENU_ROOT);
            new_locations.remove(ShortcutLocationFlags::START_MENU);
        } else {
            new_locations.remove(flag.to_owned());
        }
    }

    // rename existing shortcuts if packTitle has changed
    let last_app_name = previous_app.map(|a| a.get_manifest_title()).unwrap_or(app_title.clone());
    let shortcuts_to_rename = unsafe_find_best_rename_candidates(&last_app_name, &app_main_exe, current_shortcuts);
    for (flag, path) in shortcuts_to_rename {
        let shortcut_file_name = get_shortcut_filename(&app_id, &app_title);

        let target_path = if let Some(parent) = path.parent() {
            parent.join(shortcut_file_name)
        } else {
            match get_path_for_shortcut_location(&app_id, &app_title, &app_authors, flag) {
                Ok(p) => p,
                Err(e) => {
                    error!("Failed to get desired path for shortcut location: {:?} ({})", flag, e);
                    continue;
                }
            }
        };

        if path != target_path {
            info!("Renaming shortcut from '{:?}' to '{:?}'.", path, target_path);
            if let Err(e) = std::fs::rename(&path, &target_path) {
                error!("Failed to rename shortcut: {}", e);
            }
        }
    }

    // add new (missing) shortcut locations
    for flag in new_locations.iter() {
        let path = match get_path_for_shortcut_location(&app_id, &app_title, &app_authors, flag) {
            Ok(p) => p,
            Err(e) => {
                error!("Failed to get desired path for shortcut location: {:?} ({})", flag, e);
                continue;
            }
        };

        if flag == ShortcutLocationFlags::START_MENU {
            if let Some(parent) = path.parent() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    error!("Failed to create parent directory for shortcut: {}", e);
                    continue;
                }
            }
        }

        info!("Creating new shortcut for flag '{:?}' ({:?}).", path, flag);

        match Lnk::create_new() {
            Ok(mut lnk) => {
                if let Err(e) = lnk.set_target_path(&app_main_exe) {
                    warn!("Failed to set target path: {}", e);
                    break;
                }

                if let Err(e) = lnk.set_working_directory(&app_work_dir) {
                    warn!("Failed to set working directory: {}", e);
                    break;
                }

                if let Err(e) = lnk.set_aumid(app_model_id.as_deref()) {
                    warn!("Failed to set app model ID: {}", e);
                    break;
                }

                if let Err(e) = lnk.set_icon_location(&app_main_exe, 0) {
                    warn!("Failed to set icon location: {}", e);
                    break;
                }

                if let Err(e) = lnk.save_as(&path) {
                    warn!("Failed to save shortcut: {}", e);
                    break;
                }
            }
            Err(e) => {
                warn!("Failed to create shortcut: {}", e);
            }
        }
    }
}

/// Refreshes a shortcut found under the app root. A missing target is pointed back at the main exe.
/// The icon and AUMID belong to the main exe, so they are only reset on shortcuts that start it: a
/// shortcut to another executable in the package keeps its own. Otherwise every such shortcut shares the
/// main exe's AUMID, and the taskbar, which keeps one pin per AUMID, drops all but one of the pins.
unsafe fn unsafe_refresh_existing_lnk(lnk: &mut Lnk, app_main_exe: &Path, app_work_dir: &Path, app_model_id: Option<&str>) {
    let target_option = lnk.get_target_path().ok();

    // set the target path to the main exe if it is missing or incorrect
    let starts_main_exe = match target_option.as_ref().filter(|p| p.exists()) {
        Some(target) => {
            // if we cannot tell, keep treating it as the main exe's shortcut, as before
            is_same_file(target, app_main_exe).unwrap_or(true)
        }
        None => {
            warn!(
                "Shortcut {:?} target does not exist, updating to mainExe and setting workdir to current.",
                lnk.get_link_path()
            );
            if let Err(e) = lnk.set_target_path(app_main_exe) {
                warn!("Failed to update shortcut target: {}", e);
            }
            if let Err(e) = lnk.set_working_directory(app_work_dir) {
                warn!("Failed to update shortcut working directory: {}", e);
            }
            true
        }
    };

    if starts_main_exe {
        // force icon refresh by resetting the icon location
        if let Err(e) = lnk.set_icon_location(app_main_exe, 0) {
            warn!("Failed to update shortcut icon location: {}", e);
        }

        if let Err(e) = lnk.set_aumid(app_model_id) {
            warn!("Failed to update shortcut app model ID: {}", e);
        }
    } else {
        info!(
            "Shortcut {:?} starts {:?}, not the main exe; keeping its icon and app model ID.",
            lnk.get_link_path(),
            target_option
        );
    }

    if let Err(e) = lnk.save() {
        warn!("Failed to save shortcut: {}", e);
    }
}

unsafe fn unsafe_find_best_rename_candidates<P: AsRef<Path>>(
    app_name: &str,
    target_path: P,
    current_shortcuts: Vec<(ShortcutLocationFlags, Lnk)>,
) -> HashMap<ShortcutLocationFlags, PathBuf> {
    use strsim::jaro_winkler;

    // group shortcuts by location flag
    let mut groups: HashMap<ShortcutLocationFlags, Vec<Lnk>> = HashMap::new();
    for (enum_val, link) in current_shortcuts.iter() {
        // filter out shortcuts which have custom arguments
        if let Ok(args) = link.get_arguments() {
            if !args.is_empty() {
                continue;
            }
        }

        // filter out shortcuts in user-pinned dir, we're not allowed to rename those
        if enum_val == &ShortcutLocationFlags::USER_PINNED {
            continue;
        }

        // filter out shortcuts which do not point to our main_exe
        if is_same_file(&target_path, link.get_target_path().unwrap_or_default()).unwrap_or(false) {
            groups.entry(enum_val.to_owned()).or_default().push(link.clone());
        }
    }

    // Determine the best matching PathBuf for each group
    let mut best_matches: HashMap<ShortcutLocationFlags, PathBuf> = HashMap::new();

    for (key, lnk_arr) in groups {
        let mut best_path: Option<(PathBuf, f64)> = None;
        for lnk in lnk_arr {
            let file_path = PathBuf::from(&lnk.my_path);
            if let Some(filename) = file_path.file_name().and_then(|n| n.to_str()) {
                // we use jaro winkler distance to determine the best match because it
                // gives an advantage to strings which share the same prefix
                let score = jaro_winkler(filename, app_name);
                if best_path.is_none() || best_path.as_ref().unwrap().1 < score {
                    best_path = Some((file_path, score));
                }
            }
        }

        if let Some(best) = best_path {
            best_matches.insert(key, best.0);
        }
    }

    best_matches
}

unsafe fn unsafe_get_shortcuts_for_root_dir<P: AsRef<Path>>(root_dir: P) -> Vec<(ShortcutLocationFlags, Lnk)> {
    let root_dir = root_dir.as_ref();
    info!("Searching for shortcuts containing root: '{:?}'", root_dir);

    let mut search_paths = Vec::new();

    match known::get_user_desktop() {
        Ok(user_desktop) => search_paths.push((ShortcutLocationFlags::DESKTOP, user_desktop, "/*.lnk")),
        Err(e) => error!("Failed to get user desktop directory, it will not be searched: {}", e),
    }

    match known::get_startup() {
        Ok(startup) => search_paths.push((ShortcutLocationFlags::STARTUP, startup, "/*.lnk")),
        Err(e) => error!("Failed to get startup directory, it will not be searched: {}", e),
    }

    match known::get_start_menu() {
        // this handles START_MENU and START_MENU_ROOT
        Ok(start_menu) => search_paths.push((ShortcutLocationFlags::START_MENU, start_menu, "/**/*.lnk")),
        Err(e) => error!("Failed to get start menu directory, it will not be searched: {}", e),
    }

    match known::get_user_pinned() {
        Ok(user_pinned) => search_paths.push((ShortcutLocationFlags::USER_PINNED, user_pinned, "/**/*.lnk")),
        Err(e) => error!("Failed to get user pinned directory, it will not be searched: {}", e),
    }

    let mut paths: Vec<(ShortcutLocationFlags, Lnk)> = Vec::new();
    for (flag, folder_root, search_pattern) in search_paths {
        let search_glob = folder_root.to_string_lossy().to_string() + search_pattern;
        info!("Searching for shortcuts in: {:?} ({})", flag, search_glob);
        if let Ok(glob_paths) = glob(&search_glob) {
            for path in glob_paths.filter_map(Result::ok) {
                trace!("Checking shortcut: '{:?}'", path);
                match Lnk::open_write(&path) {
                    Ok(properties) => {
                        if let Ok(target) = properties.get_target_path() {
                            if super::is_sub_path(&target, root_dir).unwrap_or(false) {
                                info!("Selected shortcut for update '{:?}' because target '{:?}' matched.", path, target);
                                paths.push((flag, properties));
                            }
                        } else if let Ok(work_dir) = properties.get_working_directory() {
                            if super::is_sub_path(&work_dir, root_dir).unwrap_or(false) {
                                info!("Selected shortcut for update '{:?}' because work_dir '{:?}' matched.", path, work_dir);
                                paths.push((flag, properties));
                            }
                        } else {
                            warn!("Could not resolve target or work_dir for shortcut '{:?}'.", path);
                        }
                    }
                    Err(e) => {
                        warn!("Failed to load shortcut: {}", e);
                    }
                }
            }
        }
    }
    paths
}

unsafe fn unsafe_remove_all_shortcuts_for_root_dir<P: AsRef<Path>>(root_dir: P) {
    let shortcuts = unsafe_get_shortcuts_for_root_dir(root_dir);
    for (flag, properties) in shortcuts {
        let path = properties.get_link_path();
        info!("Removing shortcut '{:?}' ({:?}).", path, flag);
        let remove_parent_if_empty = flag == ShortcutLocationFlags::START_MENU;
        if let Err(e) = unsafe_delete_lnk_file(&path, remove_parent_if_empty) {
            warn!("Failed to remove shortcut: {}", e);
        }
    }
}

unsafe fn unsafe_delete_lnk_file<P: AsRef<Path>>(path: P, remove_parent_if_empty: bool) -> Result<()> {
    let path = path.as_ref();
    if !path.exists() {
        return Ok(());
    }

    if let Err(e) = unsafe_unpin_lnk_from_start(path) {
        warn!("Failed to unpin lnk from start menu: {}", e);
    }

    util::retry_io(|| std::fs::remove_file(path))?;

    // if the parent directory is empty, remove it as well
    if remove_parent_if_empty {
        if let Some(parent_path) = path.parent() {
            if let Ok(entries) = parent_path.read_dir() {
                if entries.count() == 0 {
                    util::retry_io(|| std::fs::remove_dir(parent_path))?;
                }
            }
        }
    }

    Ok(())
}

// https://github.com/velopack/velopack/issues/100
// https://learn.microsoft.com/en-us/windows/win32/api/shobjidl/nf-shobjidl-istartmenupinnedlist-removefromlist
unsafe fn unsafe_unpin_lnk_from_start<P: AsRef<Path>>(path: P) -> Result<()> {
    let path = path.as_ref();
    if !path.exists() {
        return Ok(());
    }

    let path = string_to_wide(path);
    let item_result: IShellItem = SHCreateItemFromParsingName(path.as_pcwstr(), None)?;
    let pinned_list: IStartMenuPinnedList = create_instance(&StartMenuPin)?;
    pinned_list.RemoveFromList(&item_result)?;
    Ok(())
}

unsafe fn unsafe_run_delegate_in_com_context<T, F>(delegate: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    let sw = std::time::Instant::now();
    let t = std::thread::spawn(move || {
        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            if hr.is_err() {
                return Err(anyhow!(hr));
            }
            // This sleep is necessary to ensure that the COM context is fully initialized.
            // I don't know why we need it, but if we don't have it then subsequent COM calls
            // will break intermittently.
            std::thread::sleep(Duration::from_millis(1));
            info!("COM context initialized in {}ms", sw.elapsed().as_millis());
            let result = delegate();
            CoUninitialize();
            result
        }
    });

    t.join().map_err(|e| {
        e.downcast_ref::<Box<dyn std::error::Error + Send>>()
            .map(|err| anyhow::anyhow!(err.to_string())) // Convert to anyhow using error string
            .unwrap_or_else(|| anyhow::anyhow!("Thread panicked or returned an unknown error type"))
    })?
}

#[derive(Clone)]
struct Lnk {
    me: IShellLinkW,
    pf: IPersistFile,
    my_path: PathBuf,
}

#[allow(dead_code)]
impl Lnk {
    pub unsafe fn get_link_path(&self) -> PathBuf {
        self.my_path.clone()
    }

    pub unsafe fn get_arguments(&self) -> Result<String> {
        let mut pszargs = [0u16; 1024];
        self.me.GetArguments(&mut pszargs)?;
        let args = wide_to_string(pszargs)?;
        Ok(args)
    }

    pub unsafe fn get_description(&self) -> Result<String> {
        let mut pszdesc = [0u16; 1024];
        self.me.GetDescription(&mut pszdesc)?;
        let desc = wide_to_string(pszdesc)?;
        Ok(desc)
    }

    pub unsafe fn get_icon_location(&self) -> Result<(PathBuf, i32)> {
        let mut pszfile = [0u16; 1024];
        let mut pindex = 0;
        self.me.GetIconLocation(&mut pszfile, &mut pindex)?;
        let icon = wide_to_os_string(pszfile);
        let icon = PathBuf::from(icon);
        Ok((icon, pindex))
    }

    pub unsafe fn get_target_path(&self) -> Result<PathBuf> {
        let mut pszfile = [0u16; 1024];
        self.me.GetPath(&mut pszfile, std::ptr::null_mut(), 0)?;
        let target = wide_to_os_string(pszfile);
        let target = PathBuf::from(target);
        Ok(target)
    }

    pub unsafe fn get_aumid(&self) -> Result<Option<String>> {
        let store: IPropertyStore = self.me.cast()?;
        let value = store.GetValue(&PKEY_AppUserModel_ID)?;
        let id = value.to_string();
        Ok(if id.is_empty() {
            None
        } else {
            Some(id)
        })
    }

    pub unsafe fn get_working_directory(&self) -> Result<PathBuf> {
        let mut pszdir = [0u16; 1024];
        self.me.GetWorkingDirectory(&mut pszdir)?;
        let work_dir = wide_to_os_string(pszdir);
        let work_dir = PathBuf::from(work_dir);
        Ok(work_dir)
    }

    pub unsafe fn set_arguments<P: AsRef<str>>(&mut self, path: P) -> Result<()> {
        let args = string_to_wide(path.as_ref());
        Ok(self.me.SetArguments(args.as_pcwstr())?)
    }

    pub unsafe fn set_description<P: AsRef<str>>(&mut self, path: P) -> Result<()> {
        let desc = string_to_wide(path.as_ref());
        Ok(self.me.SetDescription(desc.as_pcwstr())?)
    }

    pub unsafe fn set_icon_location<P: AsRef<Path>>(&mut self, path: P, index: i32) -> Result<()> {
        let icon = string_to_wide(path.as_ref());
        Ok(self.me.SetIconLocation(icon.as_pcwstr(), index)?)
    }

    pub unsafe fn set_target_path<P: AsRef<Path>>(&mut self, path: P) -> Result<()> {
        let target = string_to_wide(path.as_ref());
        Ok(self.me.SetPath(target.as_pcwstr())?)
    }

    pub unsafe fn set_working_directory<P: AsRef<Path>>(&mut self, path: P) -> Result<()> {
        let work_dir = string_to_wide(path.as_ref());
        Ok(self.me.SetWorkingDirectory(work_dir.as_pcwstr())?)
    }

    pub unsafe fn set_aumid<P: AsRef<str>>(&mut self, app_model_id: Option<P>) -> Result<()> {
        // Set app user model ID property
        // Docs: https://docs.microsoft.com/windows/win32/properties/props-system-appusermodel-id
        let store: IPropertyStore = self.me.cast()?;
        if let Some(app_model_id) = app_model_id {
            let id = string_to_wide(app_model_id.as_ref());
            let mut variant = InitPropVariantFromStringVector(Some(&[id.as_pcwstr()]))?;
            let result = store.SetValue(&PKEY_AppUserModel_ID, &variant);
            // windows-rs no longer clears PROPVARIANT on drop, so free the string vector ourselves.
            let _ = PropVariantClear(&mut variant);
            result?;
        } else {
            let prop_variant = PROPVARIANT::default(); // defaults to VT_EMPTY
            store.SetValue(&PKEY_AppUserModel_ID, &prop_variant)?;
        }
        store.Commit()?;
        Ok(())
    }

    pub unsafe fn save(&mut self) -> Result<()> {
        if self.my_path.as_os_str().is_empty() {
            return Err(anyhow!("Cannot save shortcut without a path."));
        }
        Ok(self.pf.Save(None, true)?)
    }

    pub unsafe fn save_as<P: AsRef<Path>>(&mut self, path: P) -> Result<()> {
        let output = string_to_wide(path.as_ref());
        self.my_path = path.as_ref().to_path_buf();
        Ok(self.pf.Save(output.as_pcwstr(), true)?)
    }

    pub unsafe fn open_write<P: AsRef<Path>>(link_path: P) -> Result<Lnk> {
        let link_path = link_path.as_ref();
        let link: IShellLinkW = create_instance(&ShellLink)?;
        let persist: IPersistFile = link.cast()?;
        debug!("Loading link: {:?}", link_path);

        let link_pcwstr = string_to_wide(link_path);
        persist.Load(link_pcwstr.as_pcwstr(), STGM_READWRITE)?;

        // we don't really want to "resolve" the shortcut in the middle of an update operation
        // this can cause Windows to move the target path of a shortcut to one of our temp dirs etc

        // const SLR_NO_UI: u32 = 1;
        // const SLR_ANY_MATCH: u32 = 2;
        // const TIMEOUT_1MS: u32 = 1 << 16;
        // let flags = Lnk::SLR_NO_UI | Lnk::SLR_ANY_MATCH | Lnk::TIMEOUT_1MS;
        // if let Err(e) = link.Resolve(HWND(0), flags) {
        //     // this happens if the target path is missing and the link is broken
        //     warn!("Failed to resolve link {} ({:?})", link_path, e);
        // }

        Ok(Lnk {
            me: link,
            pf: persist,
            my_path: link_path.to_path_buf(),
        })
    }

    pub unsafe fn create_new() -> Result<Lnk> {
        let link: IShellLinkW = create_instance(&ShellLink)?;
        let persist: IPersistFile = link.cast()?;
        Ok(Lnk {
            me: link,
            pf: persist,
            my_path: PathBuf::new(),
        })
    }
}

impl std::fmt::Debug for Lnk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Lnk({:?})", self.my_path)
    }
}

#[test]
#[ignore]
fn test_unpin_shortcut() {
    unsafe {
        unsafe_run_delegate_in_com_context(|| {
            let path = r"C:\Users\Caelan\Desktop\Discord.lnk";
            unsafe_unpin_lnk_from_start(path)?;
            Ok(())
        })
        .unwrap();
    }
}
#[test]
#[ignore]
fn test_shortcut_intense_intermittent() {
    let startmenu = known::get_start_menu().unwrap();
    let lnk_path = Path::new(&startmenu).join("Programs").join(format!("{}.lnk", "veloshortcuttest"));
    let target = "C:\\Users\\Caelan\\AppData\\Local\\Discord\\Update.exe";
    let work = "C:\\Users\\Caelan\\AppData\\Local\\Discord";

    let mut i = 0;
    while i < 100 {
        unsafe {
            let p1 = lnk_path.to_string_lossy().to_string().clone();
            unsafe_run_delegate_in_com_context(move || {
                let mut l = Lnk::create_new().unwrap();
                l.set_target_path(&target).unwrap();
                l.set_working_directory(&work).unwrap();
                l.save_as(&p1).unwrap();
                Ok(())
            })
            .unwrap();
        }
        assert!(lnk_path.exists());
        util::retry_io(|| std::fs::remove_file(&lnk_path)).unwrap();
        assert!(!lnk_path.exists());
        i += 1;
    }
}

#[test]
fn test_bitwise_flags_add_subtract_correctly() {
    let prev_locations = ShortcutLocationFlags::DESKTOP | ShortcutLocationFlags::START_MENU_ROOT;
    let next_locations = ShortcutLocationFlags::STARTUP | ShortcutLocationFlags::DESKTOP | ShortcutLocationFlags::START_MENU;

    let deleted_locations = prev_locations - next_locations;
    let same_locations = prev_locations & next_locations;
    let new_locations = next_locations - prev_locations;

    assert_eq!(deleted_locations, ShortcutLocationFlags::START_MENU_ROOT);
    assert_eq!(same_locations, ShortcutLocationFlags::DESKTOP);
    assert_eq!(new_locations, ShortcutLocationFlags::STARTUP | ShortcutLocationFlags::START_MENU);
}

#[test]
#[ignore]
fn test_can_resolve_existing_shortcut() {
    let link_path = r"C:\Users\Caelan\Desktop\Discord.lnk";

    unsafe {
        unsafe_run_delegate_in_com_context(move || {
            let l = Lnk::open_write(link_path).unwrap();
            let target = l.get_target_path().unwrap().to_string_lossy().to_string();
            assert_eq!(target, "C:\\Users\\Caelan\\AppData\\Local\\Discord\\Update.exe");
            Ok(())
        })
        .unwrap();
    }
}

#[test]
fn test_shortcut_full_integration() {
    unsafe {
        unsafe fn test_create_lnk(link_path: &str, target: &str, work: &str, aumid: Option<&str>) {
            let mut l = Lnk::create_new().unwrap();
            l.set_target_path(target).unwrap();
            l.set_working_directory(work).unwrap();
            l.set_aumid(aumid).unwrap();
            l.save_as(link_path).unwrap();
        }

        unsafe_run_delegate_in_com_context(move || {
            let desktop = known::get_user_desktop().unwrap();
            let start_menu = known::get_start_menu().unwrap();
            let start_menu_subfolder = Path::new(&start_menu).join("TestVelopackTest1234");
            let target = r"C:\Users\Caelan\AppData\Local\NonExistingAppHello123\current\HelloWorld.exe";
            let work = r"C:\Users\Caelan/appData\Local/NonExistingAppHello123\current";
            let root = r"C:\Users\Caelan/appData\Local/NonExistingAppHello123";

            let link1 = Path::new(&desktop).join("testclowd123hi.lnk");
            let link2 = Path::new(&start_menu).join("testclowd123hi.lnk");
            let link3 = start_menu_subfolder.join("testclowd123hi.lnk");

            std::fs::remove_dir_all(&start_menu_subfolder).unwrap_or_default();
            std::fs::remove_file(&link1).unwrap_or_default();
            std::fs::remove_file(&link2).unwrap_or_default();
            std::fs::remove_file(&link3).unwrap_or_default();

            assert!(!link1.exists());
            assert!(!link2.exists());
            assert!(!link3.exists());
            assert!(!start_menu_subfolder.exists());

            std::fs::create_dir_all(&start_menu_subfolder).unwrap();
            assert!(start_menu_subfolder.exists());

            let link1_str = link1.to_string_lossy();
            let link2_str = link2.to_string_lossy();
            let link3_str = link3.to_string_lossy();

            let aumid = "Some_Test_Rust_Velopack_AUMID";

            test_create_lnk(&link1_str, target, work, Some(aumid));
            test_create_lnk(&link2_str, target, work, Some(aumid));
            test_create_lnk(&link3_str, target, work, Some(aumid));

            assert!(link1.exists());
            assert!(link2.exists());
            assert!(link3.exists());

            // let ps_result = Command::new("powershell").raw_arg("Get-StartApps | Sort-Object -Property Name").output()?;
            // let ps_output = String::from_utf8_lossy(&ps_result.stdout).to_string();

            let shortcuts = unsafe_get_shortcuts_for_root_dir(&root);
            assert_eq!(shortcuts.len(), 3);
            assert_eq!(shortcuts[0].0, ShortcutLocationFlags::DESKTOP);
            assert_eq!(PathBuf::from(&shortcuts[0].1.my_path), link1);
            assert_eq!(shortcuts[1].0, ShortcutLocationFlags::START_MENU);
            assert_eq!(PathBuf::from(&shortcuts[1].1.my_path), link3);
            assert_eq!(shortcuts[2].0, ShortcutLocationFlags::START_MENU);
            assert_eq!(PathBuf::from(&shortcuts[2].1.my_path), link2);

            assert_eq!(shortcuts[0].1.get_target_path().unwrap().to_string_lossy().to_string(), target);
            assert_eq!(shortcuts[0].1.get_working_directory().unwrap().to_string_lossy().to_string(), work);

            unsafe_remove_all_shortcuts_for_root_dir(root);
            assert!(!link1.exists());
            assert!(!link2.exists());
            assert!(!link3.exists());
            assert!(!start_menu_subfolder.exists());
            Ok(())
        })
        .unwrap();
    }
}

#[test]
fn test_refresh_only_restamps_shortcuts_to_the_main_exe() {
    unsafe {
        unsafe_run_delegate_in_com_context(move || {
            let dir = tempfile::tempdir()?;
            let main_exe = dir.path().join("MainApp.exe");
            let helper_exe = dir.path().join("Helper.exe");
            std::fs::write(&main_exe, b"main")?;
            std::fs::write(&helper_exe, b"helper")?;
            let main_lnk = dir.path().join("main.lnk");
            let helper_lnk = dir.path().join("helper.lnk");

            let mut l = Lnk::create_new()?;
            l.set_target_path(&main_exe)?;
            l.save_as(&main_lnk)?;
            let mut l = Lnk::create_new()?;
            l.set_target_path(&helper_exe)?;
            l.set_icon_location(&helper_exe, 0)?;
            l.save_as(&helper_lnk)?;

            for path in [&main_lnk, &helper_lnk] {
                let mut lnk = Lnk::open_write(path)?;
                unsafe_refresh_existing_lnk(&mut lnk, &main_exe, dir.path(), Some("Test.Velopack.Aumid"));
            }

            let main = Lnk::open_write(&main_lnk)?;
            assert_eq!(main.get_icon_location()?.0, main_exe);
            assert_eq!(main.get_aumid()?.as_deref(), Some("Test.Velopack.Aumid"));

            let helper = Lnk::open_write(&helper_lnk)?;
            assert_eq!(helper.get_target_path()?, helper_exe);
            assert_eq!(helper.get_icon_location()?.0, helper_exe);
            assert_eq!(helper.get_aumid()?, None);
            Ok(())
        })
        .unwrap();
    }
}
