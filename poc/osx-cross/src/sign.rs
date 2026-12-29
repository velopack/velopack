//! codesign + stapler, on top of the apple-codesign crate (what rcodesign is made of).
use anyhow::{ensure, Context, Result};
use apple_codesign::{
    cryptography::{parse_pfx_data, InMemoryPrivateKey},
    stapling::Stapler,
    CodeSignatureFlags, SettingsScope, SigningSettings, UnifiedSigner,
};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Component, Path, PathBuf},
};
use x509_certificate::CapturedX509Certificate;

const APPLE_TIMESTAMP: &str = "http://timestamp.apple.com/ts01";
/// Bundles even when their Info.plist is missing: signing then fails, instead of sealing them as data.
const BUNDLES: [&str; 6] = ["app", "framework", "appex", "xpc", "kext", "systemextension"];
/// Where codesign's rules demand that everything is signed code.
const CODE_DIRS: [&str; 10] = [
    "MacOS",
    "Frameworks",
    "SharedFrameworks",
    "PlugIns",
    "Plug-ins",
    "XPCServices",
    "Helpers",
    "Library/Automator",
    "Library/Spotlight",
    "Library/LoginItems",
];

#[derive(clap::Args)]
pub struct IdentityArgs {
    /// Certificate and private key; without one, code is signed ad-hoc and a .pkg is left unsigned
    #[arg(long, requires = "p12_password_file")]
    pub p12_file: Option<PathBuf>,
    #[arg(long)]
    pub p12_password_file: Option<PathBuf>,
    /// RFC 3161 server, or 'none'. Apple only notarizes timestamped signatures
    #[arg(long, default_value = APPLE_TIMESTAMP)]
    pub timestamp_url: String,
}

#[derive(clap::Args)]
pub struct SignArgs {
    /// The .app bundle, signed in place
    app: PathBuf,
    /// Entitlements of the app and the executables in it
    #[arg(long)]
    entitlements: PathBuf,
    /// Entitlements of UpdateMac
    #[arg(long)]
    update_entitlements: PathBuf,
    /// Only sign UpdateMac and seal the app: everything else has been signed already
    #[arg(long)]
    shallow: bool,
    #[command(flatten)]
    identity: IdentityArgs,
}

#[derive(clap::Args)]
pub struct StapleArgs {
    /// A notarized .app or .pkg
    path: PathBuf,
}

pub struct Identity {
    cert: CapturedX509Certificate,
    key: InMemoryPrivateKey,
    timestamp_url: Option<String>,
}

impl Identity {
    pub fn load(a: &IdentityArgs) -> Result<Option<Self>> {
        let (Some(p12), Some(password)) = (&a.p12_file, &a.p12_password_file) else {
            return Ok(None);
        };
        let password = fs::read_to_string(password).context("reading the p12 password file")?;
        let data = fs::read(p12).with_context(|| format!("reading {}", p12.display()))?;
        let (cert, key) = parse_pfx_data(&data, password.trim_end_matches(['\r', '\n'])).context("opening the p12 file")?;
        Ok(Some(Identity {
            cert,
            key,
            timestamp_url: Some(a.timestamp_url.clone()).filter(|u| u != "none"),
        }))
    }

    fn apply<'a>(&'a self, s: &mut SigningSettings<'a>) -> Result<()> {
        s.set_signing_key(&self.key, self.cert.clone());
        s.chain_apple_certificates();
        s.set_team_id_from_signing_certificate();
        if let Some(url) = &self.timestamp_url {
            s.set_time_stamp_url(url.as_str())?;
        }
        Ok(())
    }

    pub fn sign_xar(&self, input: &Path, output: &Path) -> Result<()> {
        let mut s = SigningSettings::default();
        self.apply(&mut s)?;
        Ok(UnifiedSigner::new(s).sign_xar(input, output)?)
    }
}

/// The cpu types and the file type of the first slice of a thin or universal Mach-O; None for anything else.
///
/// The magic is not enough: 0xcafebabe also starts a Java class (whose version, read as a count, is never this small) and a
/// universal static library.
fn macho(path: &Path) -> Result<Option<(Vec<u32>, u32)>> {
    let mut b = Vec::new();
    let mut f = File::open(path)?;
    (&mut f).take(4096).read_to_end(&mut b)?;
    let be = |at: usize| b.get(at..at + 4).map(|v| u32::from_be_bytes(v.try_into().unwrap()));
    let is_thin = |b: &[u8]| b.len() >= 16 && b[1..4] == [0xfa, 0xed, 0xfe] && (b[0] == 0xcf || b[0] == 0xce);
    let le = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    if is_thin(&b) {
        return Ok(Some((vec![le(&b, 4)], le(&b, 12))));
    }
    let (Some(0xcafe_babe), Some(count @ 1..=19)) = (be(0), be(4)) else {
        return Ok(None);
    };
    let Some(cpus) = (0..count as usize).map(|i| be(8 + i * 20)).collect::<Option<Vec<_>>>() else {
        return Ok(None);
    };
    let mut slice = Vec::new();
    f.seek(SeekFrom::Start(be(16).unwrap_or(0) as u64))?;
    f.take(16).read_to_end(&mut slice)?;
    Ok(is_thin(&slice).then(|| (cpus, le(&slice, 12))))
}

/// Whether this is code that can be signed, which an object file (1) and the debug symbols in a .dSYM (10) are not.
pub fn is_macho(path: &Path) -> Result<bool> {
    Ok(macho(path)?.is_some_and(|(_, kind)| kind != 1 && kind != 10))
}

pub fn architectures(path: &Path) -> Result<Vec<&'static str>> {
    Ok(macho(path)?
        .with_context(|| format!("{} is not a Mach-O file", path.display()))?
        .0
        .iter()
        .filter_map(|c| match c {
            0x0100_0007 => Some("x86_64"),
            0x0100_000c => Some("arm64"),
            _ => None,
        })
        .collect())
}

/// Whether codesign treats a directory as one signed unit. A dot in the name is not enough: some are data (`x.bundle`), and
/// the .dSYM a NativeAOT build leaves next to the app has an Info.plist, but nothing to sign.
fn is_bundle(p: &Path) -> bool {
    let Some(ext) = p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase) else {
        return false;
    };
    let has_plist = ["Contents/Info.plist", "Resources/Info.plist", "Info.plist"]
        .iter()
        .any(|i| p.join(i).is_file());
    BUNDLES.contains(&ext.as_str()) || (has_plist && ext != "dsym")
}

/// Whether a directory has to stay where it is, because it has code in it, or links that could lead out of it.
fn has_code(dir: &Path) -> Result<bool> {
    for e in walkdir::WalkDir::new(dir).min_depth(1) {
        let e = e?;
        let kind = e.file_type();
        if kind.is_symlink() || (kind.is_dir() && is_bundle(e.path())) || (kind.is_file() && is_macho(e.path())?) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Fails when a relative link in `dir` leads out of it, so that moving the directory would break the link.
fn ensure_links_stay_inside(dir: &Path) -> Result<()> {
    for e in walkdir::WalkDir::new(dir).min_depth(1) {
        let e = e?;
        if !e.path_is_symlink() {
            continue;
        }
        let mut depth = e.depth() as i64 - 1;
        for c in fs::read_link(e.path())?.components() {
            depth += match c {
                Component::ParentDir => -1,
                Component::Normal(_) => 1,
                _ => 0,
            };
            ensure!(
                depth >= 0,
                "{} leads out of {}, which cannot stay where it is: codesign takes a directory with a dot in its name for a bundle",
                e.path().display(),
                dir.display()
            );
        }
    }
    Ok(())
}

/// Moves what is not code out of e.g. Contents/MacOS to Contents/Resources/MacOS and links to it from the old place.
///
/// codesign seals such a file (a .NET app's .dll and .json files) by writing its signature to an extended attribute,
/// which neither Linux nor a nupkg can carry. A link and a resource are both sealed in CodeResources instead. This is
/// what Velopack already does for sq.version, and the approach of PR #1065. A directory with a dot in its name (as in
/// runtimes/osx.10.12-x64) moves as a whole, since codesign rejects it as a broken bundle; code is allowed in Resources.
fn relocate(contents: &Path, rel: &Path) -> Result<()> {
    let mut entries = fs::read_dir(contents.join(rel))?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let (path, kind, rel_path) = (e.path(), e.file_type()?, rel.join(e.file_name()));
        if kind.is_symlink() || (kind.is_dir() && is_bundle(&path)) || (kind.is_file() && is_macho(&path)?) {
            continue;
        }
        if kind.is_dir() {
            if path.extension().is_some() {
                ensure_links_stay_inside(&path)?;
            } else if has_code(&path)? {
                relocate(contents, &rel_path)?;
                continue;
            }
        }
        let target = Path::new("Resources").join(&rel_path);
        let to = contents.join(&target);
        ensure!(fs::symlink_metadata(&to).is_err(), "{} already exists", to.display());
        fs::create_dir_all(to.parent().unwrap())?;
        fs::rename(&path, &to)?;
        let link = PathBuf::from("../".repeat(rel.components().count())).join(target);
        #[cfg(unix)]
        std::os::unix::fs::symlink(link, &path)?;
        #[cfg(windows)]
        if kind.is_dir() {
            std::os::windows::fs::symlink_dir(link, &path)?;
        } else {
            std::os::windows::fs::symlink_file(link, &path)?;
        }
    }
    Ok(())
}

/// Relocates in the app and, unless they are signed already, in the bundles inside it, innermost first.
fn relocate_all(app: &Path, shallow: bool) -> Result<()> {
    let mut bundles = vec![app.join("Contents")];
    if !shallow {
        for e in walkdir::WalkDir::new(app).min_depth(1) {
            let e = e?;
            if e.file_type().is_dir() && is_bundle(e.path()) && e.path().join("Contents/Info.plist").is_file() {
                bundles.push(e.path().join("Contents"));
            }
        }
    }
    bundles.sort_by_key(|b| std::cmp::Reverse(b.components().count()));
    for contents in bundles {
        for dir in CODE_DIRS {
            if fs::symlink_metadata(contents.join(dir)).is_ok_and(|m| m.is_dir()) {
                relocate(&contents, Path::new(dir))?;
            }
        }
    }
    Ok(())
}

/// Matches exactly this path in the '/'-separated form that apple-codesign compares.
fn exclusion_pattern(rel: &str) -> String {
    let mut out = String::new();
    for c in rel.chars() {
        match c {
            '*' | '?' | '[' | ']' => out.extend(['[', c, ']']),
            '\\' => out.push('/'),
            _ => out.push(c),
        }
    }
    out
}

#[allow(clippy::permissions_set_readonly_false)] // until it is signed
fn make_writable(path: &Path, restore: &mut Vec<(PathBuf, fs::Permissions)>) -> Result<()> {
    let old = fs::metadata(path)?.permissions();
    if old.readonly() {
        let mut new = old.clone();
        new.set_readonly(false);
        fs::set_permissions(path, new)?;
        restore.push((path.into(), old));
    }
    Ok(())
}

pub fn sign(a: SignArgs) -> Result<()> {
    let app = crate::pkg::resolve_link(&a.app)?;
    let info: plist::Dictionary = plist::from_file(app.join("Contents/Info.plist")).context("reading Info.plist")?;
    let main = Path::new("Contents/MacOS").join(
        info.get("CFBundleExecutable")
            .and_then(|v| v.as_string())
            .context("no CFBundleExecutable")?,
    );
    ensure!(is_macho(&app.join(&main))?, "CFBundleExecutable {} is not a Mach-O file", main.display());
    let entitlements = fs::read_to_string(&a.entitlements)?;
    let update_entitlements = fs::read_to_string(&a.update_entitlements)?;
    let identity = Identity::load(&a.identity)?;
    relocate_all(&app, a.shallow)?;

    let mut s = SigningSettings::default();
    if let Some(i) = &identity {
        i.apply(&mut s)?;
    }
    s.set_shallow(a.shallow);
    s.set_code_signature_flags(SettingsScope::Main, CodeSignatureFlags::RUNTIME);
    s.set_entitlements_xml(SettingsScope::Main, &entitlements)?;

    // Nested code inherits neither flags nor entitlements, so give each its own, as codesign --deep does.
    let mut restore = Vec::new();
    for e in walkdir::WalkDir::new(&app).min_depth(1).sort_by_file_name() {
        let e = e?;
        let rel = e.path().strip_prefix(&app)?;
        let rel_str = rel.to_str().context("path is not UTF-8")?;
        ensure!(
            cfg!(windows) || !rel_str.contains('\\'),
            "{} has a backslash in its name, which cannot be sealed",
            e.path().display()
        );
        let scope = SettingsScope::Path(rel_str.to_string());
        let updater = rel == Path::new("Contents/MacOS/UpdateMac");
        let kind = e.file_type();
        let signable = kind.is_file() && is_macho(e.path())?;
        if signable || (kind.is_file() && e.file_name() == "CodeResources") {
            make_writable(e.path(), &mut restore)?;
        }
        if rel == main {
            continue;
        }
        // What is excluded is sealed as it is.
        if kind.is_file() && apple_codesign::path_is_macho(e.path())? && (!signable || (a.shallow && !updater)) {
            s.add_path_exclusion(&exclusion_pattern(rel_str))?;
            continue;
        }
        if a.shallow && !updater {
            continue;
        }
        if kind.is_dir() && is_bundle(e.path()) {
            s.set_code_signature_flags(scope.clone(), CodeSignatureFlags::RUNTIME);
            if rel.extension().is_some_and(|x| x == "app" || x == "xpc" || x == "appex") {
                s.set_entitlements_xml(scope, &entitlements)?;
            }
        } else if signable {
            s.set_code_signature_flags(scope.clone(), CodeSignatureFlags::RUNTIME);
            if macho(e.path())?.is_some_and(|(_, kind)| kind == 2) {
                s.set_entitlements_xml(
                    scope,
                    if updater {
                        &update_entitlements
                    } else {
                        &entitlements
                    },
                )?;
            }
        }
    }
    let result = UnifiedSigner::new(s).sign_path_in_place(&app);
    for (path, permissions) in restore {
        fs::set_permissions(path, permissions)?;
    }
    Ok(result?)
}

pub fn staple(a: StapleArgs) -> Result<()> {
    Ok(Stapler::new()?.staple_path(&a.path)?)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    use apple_codesign::{macho_builder::MachOBuilder, MachFile};

    fn write_macho(path: &Path, kind: u32) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, MachOBuilder::new_aarch64(kind).write_macho().unwrap()).unwrap();
    }

    fn make_bundle(app: &Path) -> PathBuf {
        let contents = app.join("Contents");
        write_macho(&contents.join("MacOS/App"), 2);
        write_macho(&contents.join("MacOS/UpdateMac"), 2);
        write_macho(&contents.join("MacOS/lib.dylib"), 6);
        fs::write(contents.join("MacOS/App.dll"), "MZ").unwrap();
        let info = [
            ("CFBundleExecutable", "App"),
            ("CFBundleIdentifier", "a.b"),
            ("CFBundlePackageType", "APPL"),
        ];
        let info: plist::Dictionary = info.into_iter().map(|(k, v)| (k.to_string(), plist::Value::from(v))).collect();
        plist::to_file_xml(contents.join("Info.plist"), &info).unwrap();
        contents
    }

    fn sign_adhoc(app: &Path, shallow: bool) -> Result<()> {
        let mut entitlements = tempfile::NamedTempFile::new()?;
        plist::to_writer_xml(&mut entitlements, &plist::Dictionary::from_iter([("test", true)]))?;
        sign(SignArgs {
            app: app.into(),
            entitlements: entitlements.path().into(),
            update_entitlements: entitlements.path().into(),
            shallow,
            identity: IdentityArgs {
                p12_file: None,
                p12_password_file: None,
                timestamp_url: "none".into(),
            },
        })
    }

    fn sealed(contents: &Path) -> Vec<String> {
        let d: plist::Dictionary = plist::from_file(contents.join("_CodeSignature/CodeResources")).unwrap();
        d["files2"].as_dictionary().unwrap().keys().cloned().collect()
    }

    fn is_signed(path: &Path) -> bool {
        let data = fs::read(path).unwrap();
        let mach = MachFile::parse(&data).unwrap();
        let signed = mach.nth_macho(0).unwrap().code_signature().unwrap().is_some();
        signed
    }

    #[test]
    fn awkward_content_is_sealed() {
        let t = tempfile::tempdir().unwrap();
        let app = t.path().join("We ird <Ünï> & \"x\" [1]*.app");
        let c = make_bundle(&app);
        let inner = make_bundle(&c.join("Helpers/In.app"));
        // the RID directories of old .NET packages, a NativeAOT build's symbols, and data that looks like a bundle or Mach-O
        write_macho(&c.join("MacOS/runtimes/osx.10.12-x64/native/n.dylib"), 6);
        write_macho(&c.join("MacOS/App.dSYM/Contents/Resources/DWARF/App"), 10);
        fs::write(c.join("MacOS/App.dSYM/Contents/Info.plist"), "").unwrap();
        write_macho(&c.join("MacOS/obj.o"), 1);
        fs::create_dir_all(c.join("MacOS/x.bundle")).unwrap();
        fs::write(c.join("MacOS/x.bundle/f"), "").unwrap();
        fs::write(c.join("MacOS/A.class"), b"\xca\xfe\xba\xbe\0\0\0\x34").unwrap();
        fs::write(c.join("MacOS/none"), b"\xca\xfe\xba\xbe\0\0\0\0").unwrap();
        fs::create_dir_all(c.join("Frameworks")).unwrap();
        fs::write(c.join("Frameworks/readme.txt"), "x").unwrap();
        fs::create_dir_all(c.join("Resources")).unwrap();
        std::os::unix::fs::symlink("nowhere", c.join("Resources/dangling")).unwrap();

        for _ in 0..2 {
            sign_adhoc(&app, false).unwrap();
            let names = sealed(&c);
            for n in [
                "Frameworks/readme.txt",
                "Helpers/In.app",
                "MacOS/App.dSYM",
                "MacOS/x.bundle",
                "Resources/MacOS/obj.o",
                "Resources/MacOS/x.bundle/f",
                "Resources/MacOS/A.class",
                "Resources/MacOS/none",
                "Resources/MacOS/runtimes/osx.10.12-x64/native/n.dylib",
                "Resources/dangling",
            ] {
                assert!(names.iter().any(|s| s == n), "{n} is not in {names:?}");
            }
            assert!(sealed(&inner).contains(&"MacOS/App.dll".to_string()));
            assert!(is_signed(&c.join("MacOS/runtimes/osx.10.12-x64/native/n.dylib")));
            assert!(!is_signed(&c.join("Resources/MacOS/App.dSYM/Contents/Resources/DWARF/App")));
        }
    }

    #[test]
    fn shallow_signs_only_the_app_and_the_updater() {
        let t = tempfile::tempdir().unwrap();
        let c = make_bundle(&t.path().join("A.app"));
        write_macho(&c.join("MacOS/odd [1]*?.dylib"), 6);
        sign_adhoc(&t.path().join("A.app"), false).unwrap();
        // Another, otherwise valid signature
        let libs = [c.join("MacOS/lib.dylib"), c.join("MacOS/odd [1]*?.dylib")];
        for lib in &libs {
            let mut s = SigningSettings::default();
            s.set_binary_identifier(SettingsScope::Main, "signed.elsewhere");
            UnifiedSigner::new(s).sign_path_in_place(lib).unwrap();
        }
        let before = libs.each_ref().map(|l| fs::read(l).unwrap());
        write_macho(&c.join("MacOS/UpdateMac"), 2);
        sign_adhoc(&t.path().join("A.app"), true).unwrap();
        assert!(before == libs.each_ref().map(|l| fs::read(l).unwrap()));
        assert!(is_signed(&c.join("MacOS/UpdateMac")));
    }

    #[test]
    fn read_only_files_keep_their_mode() {
        use std::os::unix::fs::PermissionsExt;
        // Root may write to them anyway, so this only fails for others if the mode is not lifted.
        let t = tempfile::tempdir().unwrap();
        let lib = make_bundle(&t.path().join("A.app")).join("MacOS/lib.dylib");
        fs::set_permissions(&lib, fs::Permissions::from_mode(0o444)).unwrap();
        sign_adhoc(&t.path().join("A.app"), false).unwrap();
        assert!(is_signed(&lib));
        assert_eq!(fs::metadata(&lib).unwrap().permissions().mode() & 0o777, 0o444);
    }

    #[test]
    fn relocation_does_not_break_links() {
        let t = tempfile::tempdir().unwrap();
        let macos = make_bundle(&t.path().join("A.app")).join("MacOS");
        fs::create_dir_all(macos.join("data")).unwrap();
        fs::write(macos.join("data/f"), "f").unwrap();
        std::os::unix::fs::symlink("../UpdateMac", macos.join("data/up")).unwrap();
        relocate_all(&t.path().join("A.app"), false).unwrap();
        assert!(macos.join("data/up").exists());
        assert!(fs::read_link(macos.join("data/f")).is_ok());
        fs::create_dir_all(macos.join("a.b")).unwrap();
        std::os::unix::fs::symlink("../UpdateMac", macos.join("a.b/up")).unwrap();
        assert!(relocate_all(&t.path().join("A.app"), false).is_err());
    }

    #[test]
    fn relocate_links_only_what_is_not_code() {
        let t = tempfile::tempdir().unwrap();
        let macos = t.path().join("Contents/MacOS");
        fs::create_dir_all(macos.join("mixed/data")).unwrap();
        fs::create_dir_all(macos.join("fr")).unwrap();
        let macho = [0xcf, 0xfa, 0xed, 0xfe, 12, 0, 0, 1, 0, 0, 0, 0, 6, 0, 0, 0];
        fs::write(macos.join("App"), macho).unwrap();
        fs::write(macos.join("App.dll"), "MZ").unwrap();
        fs::write(macos.join("fr/App.resources.dll"), "fr").unwrap();
        fs::write(macos.join("mixed/lib.dylib"), macho).unwrap();
        fs::write(macos.join("mixed/data/x.txt"), "x").unwrap();
        let contents = t.path().join("Contents");
        relocate(&contents, Path::new("MacOS")).unwrap();
        relocate(&contents, Path::new("MacOS")).unwrap();
        let link = |p: &str| fs::read_link(macos.join(p)).ok().map(|l| l.to_str().unwrap().to_string());
        assert_eq!(link("App"), None);
        assert_eq!(link("mixed/lib.dylib"), None);
        assert_eq!(link("App.dll").unwrap(), "../Resources/MacOS/App.dll");
        assert_eq!(link("fr").unwrap(), "../Resources/MacOS/fr");
        assert_eq!(link("mixed/data").unwrap(), "../../Resources/MacOS/mixed/data");
        assert_eq!(fs::read_to_string(macos.join("mixed/data/x.txt")).unwrap(), "x");
        assert_eq!(fs::read_to_string(macos.join("fr/App.resources.dll")).unwrap(), "fr");
    }
}
