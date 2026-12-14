use crate::locale_constants::{EN_US_FTL, LOCALE_SOURCES};
use fluent::FluentArgs;
use fluent_bundle::concurrent::FluentBundle;
use fluent_bundle::FluentResource;
use fluent_langneg::{convert_vec_str_to_langids_lossy, negotiate_languages, NegotiationStrategy};
use std::sync::OnceLock;
use unic_langid::LanguageIdentifier as UnicLanguageIdentifier;

static BUNDLE: OnceLock<FluentBundle<FluentResource>> = OnceLock::new();

const DEFAULT_LOCALE: (&str, &str) = ("en-US", EN_US_FTL);

fn match_locales<'a, S: AsRef<str>>(requested: &[S], available: &'a [(&'a str, &'a str)]) -> Option<(&'a str, &'a str)> {
    let trimmed: Vec<&str> = requested.iter().map(|tag| tag.as_ref().trim()).filter(|tag| !tag.is_empty()).collect();
    if trimmed.is_empty() {
        return None;
    }

    let requested = convert_vec_str_to_langids_lossy(trimmed);
    if requested.is_empty() {
        return None;
    }

    let tags: Vec<&str> = available.iter().map(|(tag, _)| *tag).collect();
    let langids = convert_vec_str_to_langids_lossy(tags.iter());

    let matches = negotiate_languages(&requested, &langids, None, NegotiationStrategy::Matching);
    let matched = matches.first()?;
    langids.iter().position(|language| language == *matched).map(|idx| available[idx])
}

#[cfg(test)]
fn negotiate_locale<'a>(requested: &str, available: &'a [(&'a str, &'a str)], default: (&'a str, &'a str)) -> (&'a str, &'a str) {
    match_locales(&[requested], available).unwrap_or(default)
}

/// Prefer the ordered app-language list when any entry matches an available catalog.
/// An empty, failed, or unmatched preference list keeps the sys-locale path.
fn choose_locale<'a, S1: AsRef<str>, S2: AsRef<str>>(
    preferred: &[S1],
    system: &[S2],
    available: &'a [(&'a str, &'a str)],
    default: (&'a str, &'a str),
) -> (&'a str, &'a str) {
    if let Some(matched) = match_locales(preferred, available) {
        return matched;
    }
    match_locales(system, available).unwrap_or(default)
}

/// Detect the preferred app/system locale and pick the best available .ftl resource.
/// Falls back to en-US if no match.
fn select_locale() -> (&'static str, &'static str) {
    // Test builds serialize this with the apartment probes. Production reaches
    // this function once, through `BUNDLE.get_or_init`, and does not lock.
    #[cfg(all(test, windows))]
    let _probe = winrt::lock_probe();
    let preferred = preferred_app_languages();
    let system: Vec<String> = sys_locale::get_locales().collect();
    choose_locale(&preferred, &system, LOCALE_SOURCES, DEFAULT_LOCALE)
}

#[cfg(not(windows))]
fn preferred_app_languages() -> Vec<String> {
    Vec::new()
}

#[cfg(windows)]
fn preferred_app_languages() -> Vec<String> {
    winrt::preferred_languages()
}

#[cfg(windows)]
mod winrt {
    use std::ffi::c_void;

    const RO_INIT_SINGLETHREADED: i32 = 0;
    #[cfg(test)]
    const RO_INIT_MULTITHREADED: i32 = 1;
    const RPC_E_CHANGED_MODE: i32 = 0x8001_0106u32 as i32;
    const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;
    const MAX_PREFERRED_LANGUAGES: u32 = 64;
    // IUnknown, then IInspectable, then the interface methods in IDL order.
    const SLOT_RELEASE: usize = 2;
    const SLOT_GET_AT: usize = 6;
    const SLOT_GET_SIZE: usize = 7;
    const SLOT_GET_LANGUAGES: usize = 9;
    const CLASS_NAME: &str = "Windows.System.UserProfile.GlobalizationPreferences";
    // IGlobalizationPreferencesStatics, windows.system.userprofile.idl.
    const IID_GLOBALIZATION_PREFERENCES_STATICS: Guid = Guid {
        data1: 0x01bf_4326,
        data2: 0xed37,
        data3: 0x4e96,
        data4: [0xb0, 0xe9, 0xc1, 0x34, 0x0d, 0x1e, 0xa1, 0x58],
    };

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
        fn FreeLibrary(module: *mut c_void) -> i32;
    }

    struct SystemDll(*mut c_void);

    impl SystemDll {
        fn as_ptr(&self) -> *mut c_void {
            self.0
        }
    }

    impl Drop for SystemDll {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { FreeLibrary(self.0) };
                self.0 = std::ptr::null_mut();
            }
        }
    }

    // RoUninitialize tears WinRT down for the process when it releases the
    // last initialization. Tests hold one mutex at each entry that can read.
    #[cfg(test)]
    pub(super) fn lock_probe() -> std::sync::MutexGuard<'static, ()> {
        PROBE_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[cfg(test)]
    static PROBE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[derive(Clone, Copy)]
    struct Combase {
        ro_initialize: unsafe extern "system" fn(i32) -> i32,
        ro_uninitialize: unsafe extern "system" fn(),
        ro_get_activation_factory: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32,
        windows_create_string: unsafe extern "system" fn(*const u16, u32, *mut *mut c_void) -> i32,
        windows_delete_string: unsafe extern "system" fn(*mut c_void) -> i32,
        windows_get_string_raw_buffer: unsafe extern "system" fn(*mut c_void, *mut u32) -> *const u16,
    }

    struct Apartment {
        uninitialize: Option<unsafe extern "system" fn()>,
    }

    impl Drop for Apartment {
        fn drop(&mut self) {
            if let Some(uninitialize) = self.uninitialize.take() {
                unsafe { uninitialize() };
            }
        }
    }

    struct HString {
        value: *mut c_void,
        delete_string: unsafe extern "system" fn(*mut c_void) -> i32,
    }

    impl Drop for HString {
        fn drop(&mut self) {
            if !self.value.is_null() {
                unsafe { (self.delete_string)(self.value) };
                self.value = std::ptr::null_mut();
            }
        }
    }

    struct ComPtr(*mut c_void);

    impl Drop for ComPtr {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { release(self.0) };
                self.0 = std::ptr::null_mut();
            }
        }
    }

    /// Ordered `GlobalizationPreferences.Languages` entries, if combase can provide them.
    /// A missing DLL or export returns an empty list so the caller keeps sys-locale.
    pub(super) fn preferred_languages() -> Vec<String> {
        let Some(module) = load_system_dll("combase.dll") else {
            return Vec::new();
        };
        let Some(combase) = bind_combase(module.as_ptr()) else {
            return Vec::new();
        };
        read_preferred_languages(&combase)
    }

    fn load_system_dll(name: &str) -> Option<SystemDll> {
        let mut wide: Vec<u16> = name.encode_utf16().collect();
        wide.push(0);
        let handle = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if handle.is_null() {
            None
        } else {
            Some(SystemDll(handle))
        }
    }

    fn bind_combase(module: *mut c_void) -> Option<Combase> {
        Some(Combase {
            ro_initialize: unsafe { fn_from_ptr(proc_address(module, b"RoInitialize\0")?) },
            ro_uninitialize: unsafe { fn_from_ptr(proc_address(module, b"RoUninitialize\0")?) },
            ro_get_activation_factory: unsafe { fn_from_ptr(proc_address(module, b"RoGetActivationFactory\0")?) },
            windows_create_string: unsafe { fn_from_ptr(proc_address(module, b"WindowsCreateString\0")?) },
            windows_delete_string: unsafe { fn_from_ptr(proc_address(module, b"WindowsDeleteString\0")?) },
            windows_get_string_raw_buffer: unsafe { fn_from_ptr(proc_address(module, b"WindowsGetStringRawBuffer\0")?) },
        })
    }

    fn proc_address(module: *mut c_void, name: &[u8]) -> Option<*mut c_void> {
        let found = unsafe { GetProcAddress(module, name.as_ptr()) };
        if found.is_null() {
            None
        } else {
            Some(found)
        }
    }

    unsafe fn fn_from_ptr<T>(ptr: *mut c_void) -> T {
        debug_assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<*mut c_void>());
        std::mem::transmute_copy(&ptr)
    }

    fn read_preferred_languages(combase: &Combase) -> Vec<String> {
        // RoInitialize is CoInitializeEx underneath. S_OK and S_FALSE are both
        // successful and each must be paired with RoUninitialize. A failure,
        // including RPC_E_CHANGED_MODE, must not be unpaired. Activation
        // factories on this runtime class are agile, so an existing MTA still
        // answers the call. All COM references drop before `_apartment` so no
        // factory pointer outlives WinRT teardown.
        let hr = unsafe { (combase.ro_initialize)(RO_INIT_SINGLETHREADED) };
        let successful = hr >= 0;
        if !successful && hr != RPC_E_CHANGED_MODE {
            return Vec::new();
        }
        let _apartment = Apartment {
            uninitialize: if successful {
                Some(combase.ro_uninitialize)
            } else {
                None
            },
        };

        let Some(class_name) = create_hstring(combase, CLASS_NAME) else {
            return Vec::new();
        };
        let mut factory_raw = std::ptr::null_mut();
        let hr = unsafe { (combase.ro_get_activation_factory)(class_name.value, &IID_GLOBALIZATION_PREFERENCES_STATICS, &mut factory_raw) };
        if hr < 0 || factory_raw.is_null() {
            return Vec::new();
        }
        let factory = ComPtr(factory_raw);

        let mut languages_raw = std::ptr::null_mut();
        let hr = unsafe {
            let get_languages: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 = vtable_fn(factory.0, SLOT_GET_LANGUAGES);
            get_languages(factory.0, &mut languages_raw)
        };
        if hr < 0 || languages_raw.is_null() {
            return Vec::new();
        }
        let languages = ComPtr(languages_raw);

        let mut size = 0u32;
        let hr = unsafe {
            let get_size: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32 = vtable_fn(languages.0, SLOT_GET_SIZE);
            get_size(languages.0, &mut size)
        };
        if hr < 0 || size == 0 {
            return Vec::new();
        }

        let count = size.min(MAX_PREFERRED_LANGUAGES);
        let mut result = Vec::with_capacity(count as usize);
        let get_at: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 = unsafe { vtable_fn(languages.0, SLOT_GET_AT) };
        for index in 0..count {
            let mut language_raw = std::ptr::null_mut();
            let hr = unsafe { get_at(languages.0, index, &mut language_raw) };
            if hr < 0 || language_raw.is_null() {
                continue;
            }
            let language = HString {
                value: language_raw,
                delete_string: combase.windows_delete_string,
            };
            if let Some(tag) = hstring_to_string(combase, language.value) {
                let tag = tag.trim();
                if !tag.is_empty() {
                    result.push(tag.to_string());
                }
            }
        }
        result
    }

    fn create_hstring(combase: &Combase, text: &str) -> Option<HString> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut value = std::ptr::null_mut();
        let hr = unsafe { (combase.windows_create_string)(wide.as_ptr(), wide.len() as u32, &mut value) };
        if hr < 0 || value.is_null() {
            return None;
        }
        Some(HString {
            value,
            delete_string: combase.windows_delete_string,
        })
    }

    fn hstring_to_string(combase: &Combase, value: *mut c_void) -> Option<String> {
        if value.is_null() {
            return None;
        }
        let mut length = 0u32;
        let ptr = unsafe { (combase.windows_get_string_raw_buffer)(value, &mut length) };
        if ptr.is_null() {
            return None;
        }
        let units = unsafe { std::slice::from_raw_parts(ptr, length as usize) };
        String::from_utf16(units).ok()
    }

    unsafe fn vtable_fn<T>(this: *mut c_void, slot: usize) -> T {
        let vtable = *(this as *const *const *mut c_void);
        fn_from_ptr(*vtable.add(slot))
    }

    unsafe fn release(this: *mut c_void) {
        let release_fn: unsafe extern "system" fn(*mut c_void) -> u32 = vtable_fn(this, SLOT_RELEASE);
        release_fn(this);
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn missing_system_dll_returns_none() {
            assert!(load_system_dll("velopack-no-such-combase.dll").is_none());
        }

        #[test]
        fn kernel32_does_not_export_winrt_activation() {
            let module = load_system_dll("kernel32.dll").expect("kernel32");
            assert!(bind_combase(module.as_ptr()).is_none());
        }

        #[test]
        fn preference_read_balances_roinitialize() {
            std::thread::spawn(balance_on_fresh_thread).join().expect("probe thread panicked");
        }

        #[test]
        fn mta_thread_reads_languages_without_uninitializing_mta() {
            std::thread::spawn(read_on_mta_thread).join().expect("mta probe thread panicked");
        }

        fn balance_on_fresh_thread() {
            let _lock = super::lock_probe();
            let before = apartment_probe();
            let tags = preferred_languages();
            let after = apartment_probe();
            assert_eq!(before, after, "preference read changed the apartment");
            if before.is_none() {
                assert!(tags.is_empty(), "a missing combase still returned {:?}", tags);
                return;
            }
            assert_eq!(before, Some(0), "fresh thread was already initialized");
            assert!(!tags.is_empty(), "combase loaded but returned no languages");

            let module = load_system_dll("combase.dll").expect("combase");
            let combase = bind_combase(module.as_ptr()).expect("exports");
            let outer = unsafe { (combase.ro_initialize)(RO_INIT_SINGLETHREADED) };
            assert_eq!(outer, 0, "outer RoInitialize returned {}", outer);
            let _hold = HoldInit(combase.ro_uninitialize);
            let nested_before = apartment_probe();
            let nested = preferred_languages();
            let nested_after = apartment_probe();
            drop(_hold);
            assert_eq!(nested_before, Some(1));
            assert_eq!(nested_after, Some(1), "S_FALSE initialization was not balanced");
            assert_eq!(nested, tags);
            assert_eq!(apartment_probe(), Some(0), "outer initialization was not restored");
            eprintln!("app-languages={}", tags.join(","));
        }

        fn read_on_mta_thread() {
            let _lock = super::lock_probe();
            let Some(module) = load_system_dll("combase.dll") else {
                return;
            };
            let Some(combase) = bind_combase(module.as_ptr()) else {
                return;
            };
            let outer = unsafe { (combase.ro_initialize)(RO_INIT_MULTITHREADED) };
            assert_eq!(outer, 0, "outer MTA RoInitialize returned {}", outer);
            let _hold = HoldInit(combase.ro_uninitialize);
            assert_eq!(apartment_probe(), Some(RPC_E_CHANGED_MODE));
            let tags = preferred_languages();
            assert!(!tags.is_empty(), "MTA read returned no languages");
            assert_eq!(apartment_probe(), Some(RPC_E_CHANGED_MODE), "MTA was disturbed by read");
            drop(_hold);
            assert_eq!(apartment_probe(), Some(0), "MTA uninitialize did not restore fresh thread");
        }

        fn apartment_probe() -> Option<i32> {
            let module = load_system_dll("combase.dll")?;
            let combase = bind_combase(module.as_ptr())?;
            let hr = unsafe { (combase.ro_initialize)(RO_INIT_SINGLETHREADED) };
            if hr >= 0 {
                unsafe { (combase.ro_uninitialize)() };
            }
            Some(hr)
        }

        struct HoldInit(unsafe extern "system" fn());

        impl Drop for HoldInit {
            fn drop(&mut self) {
                unsafe { (self.0)() };
            }
        }
    }
}

fn get_bundle() -> &'static FluentBundle<FluentResource> {
    BUNDLE.get_or_init(|| {
        let (lang_tag, ftl_source) = select_locale();
        info!("Locale selected: {}", lang_tag);
        let resource = FluentResource::try_new(ftl_source.to_string()).expect("Failed to parse Fluent resource");
        let lang_id: UnicLanguageIdentifier = lang_tag.parse().expect("Failed to parse language identifier");
        let mut bundle = FluentBundle::new_concurrent(vec![lang_id]);
        // Disable Unicode bidi isolation characters (U+2068/U+2069) around placeables.
        // Native OS dialog APIs (e.g. TaskDialog) render these as visible characters.
        bundle.set_use_isolating(false);
        bundle.add_resource(resource).expect("Failed to add Fluent resource");
        bundle
    })
}

pub fn init_localization() {
    let _ = get_bundle();
}

pub(crate) fn format_message(id: &str, args: Option<&FluentArgs>) -> String {
    let bundle = get_bundle();
    let msg = match bundle.get_message(id) {
        Some(m) => m,
        None => {
            warn!("Missing fluent message: {}", id);
            return id.to_string();
        }
    };
    let pattern = match msg.value() {
        Some(p) => p,
        None => {
            warn!("Fluent message has no value: {}", id);
            return id.to_string();
        }
    };
    let mut errors = Vec::new();
    let result = bundle.format_pattern(pattern, args, &mut errors);
    if !errors.is_empty() {
        warn!("Fluent formatting errors for '{}': {:?}", id, errors);
    }
    result.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_LOCALES: &[(&str, &str)] = &[("en-US", "english"), ("ru", "russian")];
    const TEST_DEFAULT: (&str, &str) = ("en-US", "english");

    #[test]
    fn exact_match_en_us() {
        assert_eq!(negotiate_locale("en-US", TEST_LOCALES, TEST_DEFAULT), ("en-US", "english"));
    }

    #[test]
    fn exact_match_ru() {
        assert_eq!(negotiate_locale("ru", TEST_LOCALES, TEST_DEFAULT), ("ru", "russian"));
    }

    #[test]
    fn language_only_match_en_gb_to_en_us() {
        assert_eq!(negotiate_locale("en-GB", TEST_LOCALES, TEST_DEFAULT), ("en-US", "english"));
    }

    #[test]
    fn language_only_match_ru_ru_to_ru() {
        assert_eq!(negotiate_locale("ru-RU", TEST_LOCALES, TEST_DEFAULT), ("ru", "russian"));
    }

    #[test]
    fn no_match_falls_back_to_default() {
        assert_eq!(negotiate_locale("ja-JP", TEST_LOCALES, TEST_DEFAULT), ("en-US", "english"));
    }

    #[test]
    fn invalid_locale_falls_back_to_default() {
        assert_eq!(negotiate_locale("!!invalid!!", TEST_LOCALES, TEST_DEFAULT), ("en-US", "english"));
    }

    #[test]
    fn empty_locale_falls_back_to_default() {
        assert_eq!(negotiate_locale("", TEST_LOCALES, TEST_DEFAULT), ("en-US", "english"));
    }

    #[test]
    fn exact_match_preferred_over_language_match() {
        let locales: &[(&str, &str)] = &[("en-US", "us"), ("en-GB", "gb")];
        assert_eq!(negotiate_locale("en-GB", locales, ("en-US", "us")), ("en-GB", "gb"));
    }

    #[test]
    fn bare_language_matches() {
        assert_eq!(negotiate_locale("en", TEST_LOCALES, TEST_DEFAULT), ("en-US", "english"));
        assert_eq!(negotiate_locale("ru", TEST_LOCALES, TEST_DEFAULT), ("ru", "russian"));
    }

    #[test]
    fn zh_hk_falls_back_to_zh_tw() {
        let locales: &[(&str, &str)] = &[("en-US", "english"), ("zh-CN", "simplified"), ("zh-TW", "traditional")];
        assert_eq!(negotiate_locale("zh-HK", locales, ("en-US", "english")), ("zh-TW", "traditional"));
    }

    const PREF_LOCALES: &[(&str, &str)] = &[("en-US", "english"), ("ru", "russian"), ("te", "telugu"), ("my", "burmese")];

    #[test]
    fn preferred_telugu_wins_over_english_system_locale() {
        assert_eq!(choose_locale(&["te-IN"], &["en-US"], PREF_LOCALES, TEST_DEFAULT), ("te", "telugu"));
    }

    #[test]
    fn preferred_burmese_wins_over_english_system_locale() {
        assert_eq!(choose_locale(&["my-MM"], &["en-US"], PREF_LOCALES, TEST_DEFAULT), ("my", "burmese"));
    }

    #[test]
    fn preferred_list_falls_through_unsupported_first_tag_to_second() {
        assert_eq!(
            choose_locale(&["af", "my", "en-US"], &["en-US"], PREF_LOCALES, TEST_DEFAULT),
            ("my", "burmese")
        );
    }

    #[test]
    fn preferred_list_respects_order_when_multiple_supported() {
        assert_eq!(
            choose_locale(&["en-GB", "my"], &["ru-RU"], PREF_LOCALES, TEST_DEFAULT),
            ("en-US", "english")
        );
        assert_eq!(choose_locale(&["my", "te"], &["en-US"], PREF_LOCALES, TEST_DEFAULT), ("my", "burmese"));
    }

    #[test]
    fn unsupported_preferred_falls_back_to_system_list() {
        assert_eq!(
            choose_locale(&["af", "zu"], &["ja-JP", "ru-RU"], PREF_LOCALES, TEST_DEFAULT),
            ("ru", "russian")
        );
    }

    #[test]
    fn empty_preferred_keeps_system_locale() {
        let empty: &[&str] = &[];
        assert_eq!(choose_locale(&["  ", ""], &["ru"], PREF_LOCALES, TEST_DEFAULT), ("ru", "russian"));
        assert_eq!(choose_locale(empty, &["ru-RU"], PREF_LOCALES, TEST_DEFAULT), ("ru", "russian"));
    }

    #[test]
    fn unmatched_preferred_and_no_system_locale_uses_default() {
        let empty: &[&str] = &[];
        assert_eq!(choose_locale(&["ja-JP"], empty, PREF_LOCALES, TEST_DEFAULT), ("en-US", "english"));
        assert_eq!(choose_locale(empty, empty, PREF_LOCALES, TEST_DEFAULT), ("en-US", "english"));
    }
}
