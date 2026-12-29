//! pkgbuild + productbuild + `pkgutil --expand-full`, for exactly the package vpk makes: one non-relocatable app in
//! /Applications, a postinstall script that starts it, and a distribution with the optional welcome/license/... pages.
use crate::{
    bom::{self, Cksum, Kind},
    sign::{Identity, IdentityArgs},
    xar::{self, escape},
};
use anyhow::{bail, ensure, Context, Result};
use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use std::{
    fs::{self, File},
    io::{BufReader, BufWriter, Read, Write},
    path::{Component, Path, PathBuf},
    time::UNIX_EPOCH,
};

/// Everything is installed as root:wheel.
pub const GID: u32 = 0;

#[derive(clap::Args)]
pub struct PkgArgs {
    /// The .app bundle to install
    #[arg(long)]
    app: PathBuf,
    /// Shown by Installer; defaults to the bundle's name
    #[arg(long)]
    title: Option<String>,
    /// Package identifier; defaults to CFBundleIdentifier
    #[arg(long)]
    id: Option<String>,
    /// Shell script to run after installation
    #[arg(long)]
    postinstall: Option<PathBuf>,
    #[arg(long)]
    welcome: Option<PathBuf>,
    #[arg(long)]
    license: Option<PathBuf>,
    #[arg(long)]
    readme: Option<PathBuf>,
    #[arg(long)]
    conclusion: Option<PathBuf>,
    #[arg(long)]
    out: PathBuf,
    #[command(flatten)]
    identity: IdentityArgs,
}

#[derive(clap::Args)]
pub struct ExpandArgs {
    pkg: PathBuf,
    /// Must not exist yet
    out: PathBuf,
}

/// Unix mode of a path. Windows has none, so there it is derived from the content, as PR #1065 does.
pub fn mode_of(path: &Path, meta: &fs::Metadata) -> Result<u32> {
    let kind = if meta.is_symlink() {
        0o120000
    } else if meta.is_dir() {
        0o040000
    } else {
        0o100000
    };
    #[cfg(unix)]
    let perm = {
        let _ = path;
        std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o777
    };
    #[cfg(not(unix))]
    let perm = if !meta.is_file() || crate::sign::is_macho(path)? {
        0o755
    } else {
        0o644
    };
    Ok(kind | perm)
}

struct Cpio<W: Write> {
    out: W,
    ino: u32,
}

impl<W: Write> Cpio<W> {
    fn entry(&mut self, name: &str, mode: u32, mtime: u32, size: u64, mut data: impl Read) -> Result<()> {
        // odc has 11 octal digits for the size; pkgbuild has the same limit without --large-payload.
        ensure!(size < 1 << 33, "{name} is larger than the 8 GiB a cpio payload can store");
        self.ino = (self.ino + 1) & 0o777777;
        let nlink = if mode & 0o170000 == 0o040000 {
            2
        } else {
            1
        };
        write!(
            self.out,
            "070707{:06o}{:06o}{mode:06o}{:06o}{GID:06o}{nlink:06o}{:06o}{mtime:011o}{:06o}{size:011o}{name}\0",
            0,
            self.ino,
            0,
            0,
            name.len() + 1
        )?;
        let copied = std::io::copy(&mut data, &mut self.out)?;
        ensure!(copied == size, "{name} changed while it was being packaged");
        Ok(())
    }

    fn finish(mut self) -> Result<W> {
        self.entry("TRAILER!!!", 0, 0, 0, std::io::empty())?;
        Ok(self.out)
    }
}

struct Tree {
    entries: Vec<bom::Entry>,
    files: u64,
    bytes: u64,
}

fn write_payload(app: &Path, bundle: &str, out: &Path) -> Result<Tree> {
    let mut cpio = Cpio {
        out: GzEncoder::new(BufWriter::new(File::create(out)?), Compression::default()),
        ino: 0,
    };
    let dir = |mtime| bom::Entry {
        parent: 0,
        name: ".".into(),
        mode: 0o40755,
        mtime,
        kind: Kind::Dir,
    };
    let mut tree = Tree {
        entries: vec![dir(0)],
        files: 1,
        bytes: 0,
    };
    let mut parents: Vec<usize> = vec![0];
    for e in walkdir::WalkDir::new(app).sort_by_file_name() {
        let e = e?;
        let meta = e.metadata()?;
        let mode = mode_of(e.path(), &meta)?;
        let mtime = meta.modified()?.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) as u32;
        if e.depth() == 0 {
            tree.entries[0].mtime = mtime;
            cpio.entry(".", 0o40755, mtime, 0, std::io::empty())?;
        }
        let name = if e.depth() == 0 {
            bundle.to_string()
        } else {
            e.file_name().to_str().context("file name is not UTF-8")?.to_string()
        };
        let rel = e.path().strip_prefix(app)?;
        let mut full = format!("./{bundle}");
        for c in rel.components() {
            full.push('/');
            full.push_str(c.as_os_str().to_str().context("file name is not UTF-8")?);
        }
        let kind = if meta.is_dir() {
            cpio.entry(&full, mode, mtime, 0, std::io::empty())?;
            Kind::Dir
        } else if meta.is_symlink() {
            let target = fs::read_link(e.path())?.to_str().context("link target is not UTF-8")?.replace('\\', "/");
            cpio.entry(&full, mode, mtime, target.len() as u64, target.as_bytes())?;
            Kind::Link { target }
        } else {
            let mut sum = Cksum::new();
            let mut src = Tee(File::open(e.path())?, &mut sum);
            cpio.entry(&full, mode, mtime, meta.len(), &mut src)?;
            Kind::File {
                size: meta.len() as u32,
                cksum: sum.finish(),
            }
        };
        tree.files += 1;
        tree.bytes += if meta.is_file() {
            meta.len()
        } else {
            0
        };
        parents.truncate(e.depth() + 1);
        let id = tree.entries.len();
        tree.entries.push(bom::Entry {
            parent: parents[e.depth()],
            name,
            mode: mode as u16,
            mtime,
            kind,
        });
        parents.push(id);
    }
    cpio.finish()?.finish()?.flush()?;
    Ok(tree)
}

struct Tee<'a>(File, &'a mut Cksum);

impl Read for Tee<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.0.read(buf)?;
        self.1.update(&buf[..n]);
        Ok(n)
    }
}

pub fn run(a: PkgArgs) -> Result<()> {
    let bundle = a
        .app
        .file_name()
        .and_then(|n| n.to_str())
        .context("--app has no usable name")?
        .to_string();
    let info: plist::Dictionary = plist::from_file(a.app.join("Contents/Info.plist")).context("reading Info.plist")?;
    let get = |k: &str| info.get(k).and_then(|v| v.as_string()).map(String::from);
    let bundle_id = get("CFBundleIdentifier").context("Info.plist has no CFBundleIdentifier")?;
    let id = a.id.unwrap_or_else(|| bundle_id.clone());
    let short_version = get("CFBundleShortVersionString").unwrap_or_default();
    let version = if short_version.is_empty() {
        "0".to_string()
    } else {
        short_version.clone()
    };
    let build = get("CFBundleVersion").unwrap_or_else(|| version.clone());
    let title = a.title.unwrap_or_else(|| bundle.trim_end_matches(".app").to_string());
    // Without arm64 here, Installer asks Apple Silicon users to install Rosetta first.
    let exe = a
        .app
        .join("Contents/MacOS")
        .join(get("CFBundleExecutable").context("Info.plist has no CFBundleExecutable")?);
    let archs = crate::sign::architectures(&exe)?.join(",");
    let identity = Identity::load(&a.identity)?;

    let tmp = tempfile::tempdir()?;
    let at = |n: &str| tmp.path().join(n);
    let tree = write_payload(&a.app, &bundle, &at("Payload"))?;
    fs::write(at("Bom"), bom::write(&tree.entries))?;
    let kbytes = tree.bytes.div_ceil(1024);

    let mut scripts = String::new();
    if let Some(p) = &a.postinstall {
        let body = fs::read(p)?;
        let mut cpio = Cpio {
            out: GzEncoder::new(File::create(at("Scripts"))?, Compression::default()),
            ino: 0,
        };
        cpio.entry(".", 0o40755, 0, 0, std::io::empty())?;
        cpio.entry("./postinstall", 0o100755, 0, body.len() as u64, &body[..])?;
        cpio.finish()?.finish()?;
        scripts = "    <scripts>\n        <postinstall file=\"./postinstall\"/>\n    </scripts>\n".into();
    }
    let (xid, xbid) = (escape(&id), escape(&bundle_id));
    fs::write(
        at("PackageInfo"),
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<pkg-info overwrite-permissions="true" relocatable="false" identifier="{xid}" postinstall-action="none" version="{v}" format-version="2" generator-version="velopack" install-location="/Applications" auth="root">
    <payload numberOfFiles="{files}" installKBytes="{kbytes}"/>
    <bundle path="./{path}" id="{xbid}" CFBundleShortVersionString="{sv}" CFBundleVersion="{bv}"/>
    <bundle-version>
        <bundle id="{xbid}"/>
    </bundle-version>
    <upgrade-bundle>
        <bundle id="{xbid}"/>
    </upgrade-bundle>
    <update-bundle/>
    <atomic-update-bundle/>
    <strict-identifier>
        <bundle id="{xbid}"/>
    </strict-identifier>
    <relocate/>
{scripts}</pkg-info>
"#,
            v = escape(&version),
            sv = escape(&short_version),
            bv = escape(&build),
            files = tree.files,
            path = escape(&bundle)
        ),
    )?;

    let pages = [
        ("welcome", &a.welcome),
        ("license", &a.license),
        ("readme", &a.readme),
        ("conclusion", &a.conclusion),
    ];
    let (mut page_xml, mut resources) = (String::new(), Vec::new());
    for (tag, file) in pages {
        if let Some(f) = file {
            let ext = f.extension().and_then(|e| e.to_str()).unwrap_or("txt");
            page_xml += &format!("    <{tag} file=\"{tag}.{}\"/>\n", escape(ext));
            resources.push((format!("Resources/{tag}.{ext}"), f.clone()));
        }
    }
    fs::write(
        at("Distribution"),
        format!(
            r##"<?xml version="1.0" encoding="utf-8"?>
<installer-gui-script minSpecVersion="2">
    <title>{t}</title>
    <domains enable_anywhere="false" enable_currentUserHome="true" enable_localSystem="true"/>
{page_xml}    <pkg-ref id="{xid}">
        <bundle-version>
            <bundle CFBundleShortVersionString="{sv}" CFBundleVersion="{bv}" id="{xbid}" path="{path}"/>
        </bundle-version>
    </pkg-ref>
    <options customize="never" require-scripts="false" hostArchitectures="{archs}"/>
    <choices-outline>
        <line choice="default">
            <line choice="{xid}"/>
        </line>
    </choices-outline>
    <choice id="default"/>
    <choice id="{xid}" visible="false">
        <pkg-ref id="{xid}"/>
    </choice>
    <pkg-ref id="{xid}" version="{v}" onConclusion="none" installKBytes="{kbytes}">#1.pkg</pkg-ref>
</installer-gui-script>
"##,
            t = escape(&title),
            v = escape(&version),
            sv = escape(&short_version),
            bv = escape(&build),
            path = escape(&bundle)
        ),
    )?;

    let mut items = vec![("Distribution".to_string(), at("Distribution"))];
    items.extend(resources);
    for n in ["Bom", "Payload", "Scripts", "PackageInfo"] {
        if at(n).exists() {
            items.push((format!("1.pkg/{n}"), at(n)));
        }
    }
    let items: Vec<_> = items
        .iter()
        .map(|(name, p)| xar::Item {
            name: name.clone(),
            source: p,
        })
        .collect();
    if let Some(identity) = identity {
        let unsigned = at("unsigned.pkg");
        xar::write(&unsigned, &items)?;
        identity.sign_xar(&unsigned, &a.out)
    } else {
        xar::write(&a.out, &items)
    }
}

/// Decodes `pbzx`, the chunked xz stream that newer Apple tools use for payloads.
fn unpbzx(mut r: impl Read, mut w: impl Write) -> Result<()> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    let chunk = u64::from_be_bytes(b);
    let mut flags = chunk;
    while flags & (1 << 24) != 0 {
        r.read_exact(&mut b)?;
        flags = u64::from_be_bytes(b);
        r.read_exact(&mut b)?;
        let len = u64::from_be_bytes(b);
        let mut data = BufReader::new((&mut r).take(len));
        if len == chunk {
            std::io::copy(&mut data, &mut w)?;
        } else {
            lzma_rs::xz_decompress(&mut data, &mut w).map_err(|e| anyhow::anyhow!("pbzx: {e:?}"))?;
        }
    }
    Ok(w.flush()?)
}

fn safe_join(root: &Path, name: &str) -> Result<PathBuf> {
    let mut out = root.to_path_buf();
    for c in Path::new(name).components() {
        match c {
            Component::CurDir => {}
            Component::Normal(n) => out.push(n),
            _ => bail!("package contains an unsafe path: {name}"),
        }
    }
    Ok(out)
}

fn extract_cpio(mut r: impl Read, root: &Path) -> Result<()> {
    // Links are created last, so no entry can be written through one.
    let mut links = Vec::new();
    loop {
        let mut h = [0u8; 76];
        r.read_exact(&mut h).context("truncated cpio archive")?;
        ensure!(&h[..6] == b"070707", "unsupported cpio format");
        let oct = |a: usize, n: usize| -> Result<u64> { Ok(u64::from_str_radix(std::str::from_utf8(&h[a..a + n])?, 8)?) };
        let (mode, name_len, size) = (oct(18, 6)?, oct(59, 6)?, oct(65, 11)?);
        let mut name = vec![0; name_len as usize];
        r.read_exact(&mut name)?;
        name.pop();
        let name = String::from_utf8(name)?;
        if name == "TRAILER!!!" {
            break;
        }
        let path = safe_join(root, &name)?;
        let mut data = (&mut r).take(size);
        match mode & 0o170000 {
            0o040000 => fs::create_dir_all(&path)?,
            0o120000 => {
                let mut target = String::new();
                data.read_to_string(&mut target)?;
                links.push((path, target));
            }
            0o100000 => {
                fs::create_dir_all(path.parent().context("bad path")?)?;
                let mut f = File::create(&path)?;
                ensure!(std::io::copy(&mut data, &mut f)? == size, "truncated cpio entry {name}");
                #[cfg(unix)]
                f.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(mode as u32 & 0o777))?;
            }
            _ => bail!("unsupported file type in package: {name}"),
        }
    }
    for (path, target) in links {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, path)?;
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(target.replace('/', "\\"), path)?;
    }
    Ok(())
}

pub fn expand(a: ExpandArgs) -> Result<()> {
    fs::create_dir(&a.out).with_context(|| format!("creating {}", a.out.display()))?;
    let archive = xar::Archive::open(&a.pkg)?;
    for m in &archive.members {
        let path = safe_join(&a.out, &m.name)?;
        fs::create_dir_all(path.parent().unwrap())?;
        let mut data = BufReader::new(archive.read(m)?);
        let leaf = m.name.rsplit('/').next().unwrap();
        if leaf != "Payload" && leaf != "Scripts" {
            std::io::copy(&mut data, &mut File::create(&path)?)?;
            continue;
        }
        fs::create_dir(&path)?;
        let mut magic = [0u8; 4];
        data.read_exact(&mut magic)?;
        if &magic == b"pbzx" {
            let mut plain = tempfile::tempfile()?;
            unpbzx(data, BufWriter::new(&mut plain))?;
            std::io::Seek::rewind(&mut plain)?;
            extract_cpio(BufReader::new(plain), &path)?;
        } else {
            extract_cpio(BufReader::new(GzDecoder::new((&magic[..]).chain(data))), &path)?;
        }
    }
    Ok(())
}
