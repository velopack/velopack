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
    #[arg(long, allow_hyphen_values = true)]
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

/// The app itself when it is given as a link: walking a link would package the link, and then files "in" it.
pub fn resolve_link(app: &Path) -> Result<PathBuf> {
    let meta = fs::symlink_metadata(app).with_context(|| format!("opening {}", app.display()))?;
    Ok(if meta.is_symlink() {
        app.canonicalize()?
    } else {
        app.to_path_buf()
    })
}

pub fn link_target(path: &Path) -> Result<String> {
    let target = fs::read_link(path)?;
    let target = target.to_str().context("link target is not UTF-8")?;
    Ok(if cfg!(windows) {
        target.replace('\\', "/")
    } else {
        target.to_string()
    })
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
            let target = link_target(e.path())?;
            cpio.entry(&full, mode, mtime, target.len() as u64, target.as_bytes())?;
            Kind::Link { target }
        } else {
            // A bigger one needs the BOM's Size64 tree, whose content is not known well enough.
            let size = u32::try_from(meta.len()).with_context(|| format!("{full} is larger than 4 GiB"))?;
            let mut sum = Cksum::new();
            let mut src = Tee(File::open(e.path())?, &mut sum);
            cpio.entry(&full, mode, mtime, meta.len(), &mut src)?;
            Kind::File { size, cksum: sum.finish() }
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
    ensure!(tree.entries.len() <= bom::MAX_PATHS, "the app has more than {} files", bom::MAX_PATHS);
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
    let tree = write_payload(&resolve_link(&a.app)?, &bundle, &at("Payload"))?;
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
            ensure!(std::io::copy(&mut data, &mut w)? == len, "truncated pbzx chunk");
        } else {
            lzma_rs::xz_decompress(&mut data, &mut w).map_err(|e| anyhow::anyhow!("pbzx: {e:?}"))?;
        }
    }
    Ok(w.flush()?)
}

/// Where to write a member. Neither `..` nor a link that was extracted earlier may lead out of `root`.
fn safe_join(root: &Path, name: &str) -> Result<PathBuf> {
    let mut out = root.to_path_buf();
    for c in Path::new(name).components() {
        match c {
            Component::CurDir => {}
            Component::Normal(n) => {
                out.push(n);
                let is_link = fs::symlink_metadata(&out).is_ok_and(|m| m.is_symlink());
                ensure!(!is_link, "package writes through a link: {name}");
            }
            _ => bail!("package contains an unsafe path: {name}"),
        }
    }
    Ok(out)
}

/// Four times what macOS allows, and enough to keep a hostile package from filling the memory.
const MAX_LINK: u64 = 4096;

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
        r.read_exact(&mut name).context("truncated cpio archive")?;
        name.pop();
        let name = String::from_utf8(name)?;
        if name == "TRAILER!!!" {
            break;
        }
        let path = safe_join(root, &name)?;
        let mut data = (&mut r).take(size);
        match mode & 0o170000 {
            0o040000 => {
                fs::create_dir_all(&path)?;
                std::io::copy(&mut data, &mut std::io::sink())?;
            }
            0o120000 => {
                ensure!(size <= MAX_LINK, "link target too long: {name}");
                let mut target = String::new();
                ensure!(data.read_to_string(&mut target)? as u64 == size, "truncated cpio entry {name}");
                links.push((name, target));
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
    // Reading to the end makes the decompressor verify its checksum.
    std::io::copy(&mut r, &mut std::io::sink()).context("corrupt payload")?;
    for (name, target) in links {
        // Checked again, now that the links before it exist.
        let path = safe_join(root, &name)?;
        fs::create_dir_all(path.parent().context("bad path")?)?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, path)?;
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(target.replace('/', "\\"), path)?;
    }
    Ok(())
}

pub fn expand(a: ExpandArgs) -> Result<()> {
    fs::create_dir(&a.out).with_context(|| format!("creating {}", a.out.display()))?;
    let result = extract(&a);
    if result.is_err() {
        let _ = fs::remove_dir_all(&a.out);
    }
    result
}

fn extract(a: &ExpandArgs) -> Result<()> {
    let archive = xar::Archive::open(&a.pkg).with_context(|| format!("opening {}", a.pkg.display()))?;
    for m in &archive.members {
        let path = safe_join(&a.out, &m.name)?;
        fs::create_dir_all(path.parent().unwrap())?;
        let mut data = BufReader::new(archive.read(m)?);
        let leaf = m.name.rsplit('/').next().unwrap();
        if leaf != "Payload" && leaf != "Scripts" {
            let copied = std::io::copy(&mut data, &mut File::create(&path)?)?;
            ensure!(copied == m.size, "{} has the wrong size", m.name);
            continue;
        }
        fs::create_dir(&path)?;
        let mut magic = [0u8; 4];
        data.read_exact(&mut magic).with_context(|| format!("{} is empty", m.name))?;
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    const DIR: u32 = 0o40755;
    const FILE: u32 = 0o100644;
    const LINK: u32 = 0o120755;

    fn payload(entries: &[(&str, u32, u64, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for (name, mode, size, data) in entries {
            write!(
                out,
                "070707{:012o}{mode:06o}{:024o}{:011o}{:06o}{size:011o}{name}\0",
                0,
                0,
                0,
                name.len() + 1
            )
            .unwrap();
            out.extend(*data);
        }
        let end = Cpio { out, ino: 0 }.finish().unwrap();
        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        gz.write_all(&end).unwrap();
        gz.finish().unwrap()
    }

    /// Expands a package with these members in a directory next to an empty one called "victim", which has to stay empty.
    fn try_expand(t: &Path, members: &[(&str, &[u8])]) -> Result<()> {
        fs::create_dir_all(t.join("victim")).unwrap();
        let mut items = Vec::new();
        for (i, (_, data)) in members.iter().enumerate() {
            fs::write(t.join(i.to_string()), data).unwrap();
        }
        let sources: Vec<_> = (0..members.len()).map(|i| t.join(i.to_string())).collect();
        for ((name, _), source) in members.iter().zip(&sources) {
            items.push(xar::Item {
                name: name.to_string(),
                source,
            });
        }
        xar::write(&t.join("x.pkg"), &items).unwrap();
        let result = expand(ExpandArgs {
            pkg: t.join("x.pkg"),
            out: t.join("out"),
        });
        assert_eq!(fs::read_dir(t.join("victim")).unwrap().count(), 0);
        assert_eq!(result.is_ok(), t.join("out").exists());
        result
    }

    #[test]
    fn hostile_payloads_are_errors() {
        let mut bad_crc = payload(&[("f", FILE, 1, b"x")]);
        let at = bad_crc.len() - 6;
        bad_crc[at] ^= 0xff;
        let good = payload(&[("f", FILE, 1, b"x")]);
        let t = tempfile::tempdir().unwrap();
        let victim = t.path().join("victim");
        let victim = victim.to_str().unwrap().as_bytes();
        let link = ("a", LINK, victim.len() as u64, victim);
        for (why, data) in [
            ("parent", payload(&[("../victim/f", FILE, 1, b"x")])),
            ("link in a link", payload(&[link, ("a/f", LINK, 1, b"x")])),
            ("size", payload(&[("f", FILE, 0o77777777777, b"x")])),
            ("link size", payload(&[("f", LINK, 1 << 32, b"x")])),
            ("device", payload(&[("f", 0o20644, 0, b"")])),
            ("checksum", bad_crc),
            ("truncated", good[..good.len() - 12].to_vec()),
            ("empty", vec![]),
        ] {
            assert!(try_expand(t.path(), &[("1.pkg/Payload", &data)]).is_err(), "{why}");
        }
        let data = payload(&[link]);
        assert!(try_expand(t.path(), &[("1.pkg/Payload", &data), ("1.pkg/Payload/a/f", b"x")]).is_err());
        // but a directory entry may have data
        let data = payload(&[("d", DIR, 4, b"junk"), ("d/f", FILE, 1, b"x")]);
        try_expand(t.path(), &[("1.pkg/Payload", &data)]).unwrap();
        assert!(t.path().join("out/1.pkg/Payload/d/f").exists());
    }

    #[test]
    fn an_app_survives_packaging() {
        let t = tempfile::tempdir().unwrap();
        let name = "We ird <Ünï> & \"x\" $y.app";
        let app = t.path().join("real.app");
        fs::create_dir_all(app.join("Contents/MacOS/empty")).unwrap();
        fs::write(
            app.join("Contents/MacOS/App"),
            [0xcf, 0xfa, 0xed, 0xfe, 12, 0, 0, 1, 0, 0, 0, 0, 2, 0, 0, 0],
        )
        .unwrap();
        fs::write(app.join("Contents/MacOS/nothing \n\\ 日本"), "").unwrap();
        symlink("no\\where", app.join("Contents/dangling")).unwrap();
        let info: plist::Dictionary = [("CFBundleExecutable", "App"), ("CFBundleIdentifier", "a&b")]
            .into_iter()
            .map(|(k, v)| (k.to_string(), plist::Value::from(v)))
            .collect();
        plist::to_file_xml(app.join("Contents/Info.plist"), &info).unwrap();
        // The app may be given as a link, whose name is then the one to install.
        symlink("real.app", t.path().join(name)).unwrap();
        run(PkgArgs {
            app: t.path().join(name),
            title: Some("-5 <\x01> & more".into()),
            id: None,
            postinstall: None,
            welcome: None,
            license: None,
            readme: None,
            conclusion: None,
            out: t.path().join("a.pkg"),
            identity: IdentityArgs {
                p12_file: None,
                p12_password_file: None,
                timestamp_url: "none".into(),
            },
        })
        .unwrap();
        let out = t.path().join("out");
        expand(ExpandArgs {
            pkg: t.path().join("a.pkg"),
            out: out.clone(),
        })
        .unwrap();
        let list = |root: &Path| -> Vec<_> {
            let entries = walkdir::WalkDir::new(root).min_depth(1).sort_by_file_name();
            let entries = entries.into_iter().map(|e| {
                let (path, kind) = (e.as_ref().unwrap().path().to_path_buf(), e.unwrap().file_type());
                let data = kind.is_file().then(|| fs::read(&path).unwrap());
                (path.strip_prefix(root).unwrap().to_path_buf(), data, fs::read_link(&path).ok())
            });
            entries.collect()
        };
        assert_eq!(list(&app), list(&out.join("1.pkg/Payload").join(name)));
        for f in ["Distribution", "1.pkg/PackageInfo"] {
            roxmltree::Document::parse(&fs::read_to_string(out.join(f)).unwrap()).unwrap();
        }
        let paths = apple_bom::ParsedBom::parse(&fs::read(out.join("1.pkg/Bom")).unwrap())
            .unwrap()
            .paths()
            .unwrap();
        assert_eq!(paths.len(), list(&app).len() + 2);
    }
}
