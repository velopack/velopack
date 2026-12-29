//! Just enough xar: an unsigned writer (apple-codesign adds signatures afterwards) and a reader for `expand-pkg`.
use anyhow::{bail, ensure, Context, Result};
use flate2::{read::ZlibDecoder, write::ZlibEncoder, Compression};
use sha1::{Digest, Sha1};
use std::{
    fmt::Write as _,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// A file to store as is, at a '/'-separated path. The members of a directory must be adjacent.
pub struct Item<'a> {
    pub name: String,
    pub source: &'a Path,
}

pub fn write(out: &Path, items: &[Item]) -> Result<()> {
    let hash = |p: &Path| -> Result<(String, u64)> {
        let mut h = Sha1::new();
        let n = std::io::copy(&mut File::open(p)?, &mut h)?;
        Ok((format!("{:x}", h.finalize()), n))
    };
    let mut toc =
        String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xar><toc><checksum style=\"sha1\"><size>20</size><offset>0</offset></checksum>");
    let now = time::OffsetDateTime::now_utc();
    write!(
        toc,
        "<creation-time>{}</creation-time>",
        now.format(time::macros::format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]Z"))?
    )?;
    let (mut id, mut offset, mut open_dir) = (0, 20u64, None::<&str>);
    for item in items {
        let (dir, name) = item.name.split_once('/').map_or((None, item.name.as_str()), |(d, n)| (Some(d), n));
        if open_dir != dir {
            if open_dir.is_some() {
                toc.push_str("</file>");
            }
            if let Some(d) = dir {
                id += 1;
                write!(toc, "<file id=\"{id}\"><name>{}</name><type>directory</type><mode>0755</mode>", escape(d))?;
            }
            open_dir = dir;
        }
        let (sum, len) = hash(item.source)?;
        id += 1;
        write!(
            toc,
            "<file id=\"{id}\"><name>{}</name><type>file</type><mode>0644</mode><data><length>{len}</length><offset>{offset}</offset>\
                <size>{len}</size><encoding style=\"application/octet-stream\"/><extracted-checksum style=\"sha1\">{sum}</extracted-checksum>\
                <archived-checksum style=\"sha1\">{sum}</archived-checksum></data></file>",
            escape(name)
        )?;
        offset += len;
    }
    if open_dir.is_some() {
        toc.push_str("</file>");
    }
    toc.push_str("</toc></xar>\n");

    let mut z = ZlibEncoder::new(Vec::new(), Compression::best());
    z.write_all(toc.as_bytes())?;
    let compressed = z.finish()?;
    let mut f = File::create(out)?;
    f.write_all(b"xar!")?;
    f.write_all(&28u16.to_be_bytes())?;
    f.write_all(&1u16.to_be_bytes())?;
    f.write_all(&(compressed.len() as u64).to_be_bytes())?;
    f.write_all(&(toc.len() as u64).to_be_bytes())?;
    f.write_all(&1u32.to_be_bytes())?; // sha1
    f.write_all(&compressed)?;
    f.write_all(&Sha1::digest(&compressed))?;
    for item in items {
        std::io::copy(&mut File::open(item.source)?, &mut f)?;
    }
    Ok(())
}

pub struct Member {
    pub name: String,
    offset: u64,
    length: u64,
    gzip: bool,
}

pub struct Archive {
    file: File,
    heap: u64,
    pub members: Vec<Member>,
}

impl Archive {
    pub fn open(path: &Path) -> Result<Self> {
        let mut file = File::open(path)?;
        let mut h = [0u8; 28];
        file.read_exact(&mut h)?;
        ensure!(&h[..4] == b"xar!", "{} is not a flat package", path.display());
        let header = u16::from_be_bytes([h[4], h[5]]) as u64;
        let toc_len = u64::from_be_bytes(h[8..16].try_into()?);
        file.seek(SeekFrom::Start(header))?;
        let mut xml = String::new();
        ZlibDecoder::new((&file).take(toc_len)).take(256 << 20).read_to_string(&mut xml)?;
        let doc = roxmltree::Document::parse(&xml)?;
        let toc = doc.descendants().find(|n| n.has_tag_name("toc")).context("xar has no toc")?;
        let mut members = Vec::new();
        collect(toc, "", &mut members)?;
        Ok(Archive {
            file,
            heap: header + toc_len,
            members,
        })
    }

    pub fn read<'a>(&'a self, m: &Member) -> Result<Box<dyn Read + 'a>> {
        (&self.file).seek(SeekFrom::Start(self.heap.checked_add(m.offset).context("bad xar offset")?))?;
        let raw = (&self.file).take(m.length);
        Ok(if m.gzip {
            Box::new(ZlibDecoder::new(raw))
        } else {
            Box::new(raw)
        })
    }
}

fn collect(parent: roxmltree::Node, prefix: &str, members: &mut Vec<Member>) -> Result<()> {
    for f in parent.children().filter(|n| n.has_tag_name("file")) {
        let child = |n: roxmltree::Node, t: &str| {
            n.children()
                .find(|c| c.has_tag_name(t))
                .and_then(|c| c.text())
                .map(str::trim)
                .map(String::from)
        };
        let name = format!("{prefix}{}", child(f, "name").context("xar file without a name")?);
        if let Some(d) = f.children().find(|c| c.has_tag_name("data")) {
            let num = |t| -> Result<u64> { Ok(child(d, t).context("incomplete xar data")?.parse()?) };
            let style = d
                .children()
                .find(|c| c.has_tag_name("encoding"))
                .and_then(|e| e.attribute("style"))
                .unwrap_or("");
            let gzip = match style {
                "application/x-gzip" => true,
                "" | "application/octet-stream" => false,
                other => bail!("unsupported xar encoding {other}"),
            };
            members.push(Member {
                name: name.clone(),
                offset: num("offset")?,
                length: num("length")?,
                gzip,
            });
        }
        collect(f, &format!("{name}/"), members)?;
    }
    Ok(())
}
