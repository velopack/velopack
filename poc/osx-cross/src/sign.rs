//! codesign + stapler, on top of the apple-codesign crate (what rcodesign is made of).
use anyhow::{ensure, Context, Result};
use apple_codesign::{
    cryptography::{parse_pfx_data, InMemoryPrivateKey},
    stapling::Stapler,
    CodeSignatureFlags, SettingsScope, SigningSettings, UnifiedSigner,
};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};
use x509_certificate::CapturedX509Certificate;

const APPLE_TIMESTAMP: &str = "http://timestamp.apple.com/ts01";
const BUNDLES: [&str; 8] = ["app", "framework", "appex", "xpc", "bundle", "plugin", "kext", "systemextension"];

#[derive(clap::Args)]
pub struct IdentityArgs {
    /// Certificate and private key; without one, code is signed ad-hoc and a .pkg is left unsigned
    #[arg(long, requires = "p12_password_file")]
    p12_file: Option<PathBuf>,
    #[arg(long)]
    p12_password_file: Option<PathBuf>,
    /// RFC 3161 server, or 'none'. Apple only notarizes timestamped signatures
    #[arg(long, default_value = APPLE_TIMESTAMP)]
    timestamp_url: String,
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

fn header(path: &Path) -> Result<Vec<u8>> {
    let mut b = Vec::new();
    File::open(path)?.take(4096).read_to_end(&mut b)?;
    Ok(b)
}

pub fn is_macho(path: &Path) -> Result<bool> {
    let b = header(path)?;
    // 0xcafebabe is also the magic of a Java class, whose next four bytes (the version) are never this small.
    Ok(b.len() >= 8 && (b[..4] == [0xcf, 0xfa, 0xed, 0xfe] || (b[..4] == [0xca, 0xfe, 0xba, 0xbe] && b[4..7] == [0; 3] && b[7] < 20)))
}

/// The cpu types and whether it is an executable (MH_EXECUTE), of a thin or universal 64-bit Mach-O.
fn inspect(path: &Path) -> Result<(Vec<u32>, bool)> {
    let b = header(path)?;
    let le = |b: &[u8], at: usize| Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?));
    let be = |at: usize| Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?));
    ensure!(is_macho(path)?, "{} is not a Mach-O file", path.display());
    if b[0] == 0xcf {
        return Ok((vec![le(&b, 4).unwrap()], le(&b, 12) == Some(2)));
    }
    let count = be(4).unwrap() as usize;
    let cpus = (0..count)
        .map(|i| be(8 + i * 20).context("truncated universal binary"))
        .collect::<Result<_>>()?;
    let mut f = File::open(path)?;
    std::io::Seek::seek(&mut f, std::io::SeekFrom::Start(be(16).context("truncated universal binary")? as u64))?;
    let mut thin = [0u8; 16];
    f.read_exact(&mut thin)?;
    Ok((cpus, le(&thin, 12) == Some(2)))
}

pub fn architectures(path: &Path) -> Result<Vec<&'static str>> {
    Ok(inspect(path)?
        .0
        .iter()
        .filter_map(|c| match c {
            0x0100_0007 => Some("x86_64"),
            0x0100_000c => Some("arm64"),
            _ => None,
        })
        .collect())
}

fn is_bundle(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| BUNDLES.contains(&e.to_ascii_lowercase().as_str()))
}

/// Moves what is not code out of Contents/MacOS to Contents/Resources/MacOS and links to it from the old place.
///
/// codesign seals such a file (a .NET app's .dll and .json files) by writing its signature to an extended attribute,
/// which neither Linux nor a nupkg can carry. A link and a resource are both sealed in CodeResources instead. This is
/// what Velopack already does for sq.version, and the approach of PR #1065.
fn relocate(dir: &Path, dest: &Path, depth: usize) -> Result<()> {
    let has_code = |d: &Path| -> Result<bool> {
        for e in walkdir::WalkDir::new(d).min_depth(1) {
            let e = e?;
            if (e.file_type().is_dir() && is_bundle(e.path())) || (e.file_type().is_file() && is_macho(e.path())?) {
                return Ok(true);
            }
        }
        Ok(false)
    };
    let mut entries = fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let (path, kind) = (e.path(), e.file_type()?);
        let to = dest.join(e.file_name());
        if kind.is_symlink() || (kind.is_dir() && is_bundle(&path)) || (kind.is_file() && is_macho(&path)?) {
            continue;
        }
        if kind.is_dir() && has_code(&path)? {
            relocate(&path, &to, depth + 1)?;
            continue;
        }
        ensure!(fs::symlink_metadata(&to).is_err(), "{} already exists", to.display());
        fs::create_dir_all(dest)?;
        fs::rename(&path, &to)?;
        let mut link = PathBuf::from("../".repeat(depth + 1) + "Resources/MacOS");
        link.extend(to.components().skip(to.components().count() - depth - 1));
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

pub fn sign(a: SignArgs) -> Result<()> {
    let info: plist::Dictionary = plist::from_file(a.app.join("Contents/Info.plist")).context("reading Info.plist")?;
    let main = Path::new("Contents/MacOS").join(
        info.get("CFBundleExecutable")
            .and_then(|v| v.as_string())
            .context("no CFBundleExecutable")?,
    );
    ensure!(
        is_macho(&a.app.join(&main))?,
        "CFBundleExecutable {} is not a Mach-O file",
        main.display()
    );
    relocate(&a.app.join("Contents/MacOS"), &a.app.join("Contents/Resources/MacOS"), 0)?;

    let entitlements = fs::read_to_string(&a.entitlements)?;
    let update_entitlements = fs::read_to_string(&a.update_entitlements)?;
    let identity = Identity::load(&a.identity)?;
    let mut s = SigningSettings::default();
    if let Some(i) = &identity {
        i.apply(&mut s)?;
    }
    s.set_shallow(a.shallow);
    s.set_code_signature_flags(SettingsScope::Main, CodeSignatureFlags::RUNTIME);
    s.set_entitlements_xml(SettingsScope::Main, &entitlements)?;

    // Nested code inherits neither flags nor entitlements, so give each its own, as codesign --deep does.
    for e in walkdir::WalkDir::new(&a.app).min_depth(1).sort_by_file_name() {
        let e = e?;
        let rel = e.path().strip_prefix(&a.app)?;
        let scope = SettingsScope::Path(rel.to_str().context("path is not UTF-8")?.to_string());
        let updater = rel == Path::new("Contents/MacOS/UpdateMac");
        if rel == main || (a.shallow && !updater) {
            continue;
        }
        if e.file_type().is_dir() && is_bundle(rel) {
            s.set_code_signature_flags(scope.clone(), CodeSignatureFlags::RUNTIME);
            if rel.extension().is_some_and(|x| x == "app" || x == "xpc" || x == "appex") {
                s.set_entitlements_xml(scope, &entitlements)?;
            }
        } else if e.file_type().is_file() && is_macho(e.path())? {
            s.set_code_signature_flags(scope.clone(), CodeSignatureFlags::RUNTIME);
            if inspect(e.path())?.1 {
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
    Ok(UnifiedSigner::new(s).sign_path_in_place(&a.app)?)
}

pub fn staple(a: StapleArgs) -> Result<()> {
    Ok(Stapler::new()?.staple_path(&a.path)?)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn relocate_links_only_what_is_not_code() {
        let t = tempfile::tempdir().unwrap();
        let macos = t.path().join("Contents/MacOS");
        fs::create_dir_all(macos.join("mixed/data")).unwrap();
        fs::create_dir_all(macos.join("fr")).unwrap();
        let macho = [0xcf, 0xfa, 0xed, 0xfe, 0, 0, 0, 0];
        fs::write(macos.join("App"), macho).unwrap();
        fs::write(macos.join("App.dll"), "MZ").unwrap();
        fs::write(macos.join("fr/App.resources.dll"), "fr").unwrap();
        fs::write(macos.join("mixed/lib.dylib"), macho).unwrap();
        fs::write(macos.join("mixed/data/x.txt"), "x").unwrap();
        let resources = t.path().join("Contents/Resources/MacOS");
        relocate(&macos, &resources, 0).unwrap();
        relocate(&macos, &resources, 0).unwrap();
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
