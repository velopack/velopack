//! Just enough xar: an unsigned writer (apple-codesign adds signatures afterwards) and a reader for `expand-pkg`.
use anyhow::{bail, ensure, Context, Result};
use base64::Engine;
use flate2::{read::ZlibDecoder, write::ZlibEncoder, Compression};
use sha1::{Digest, Sha1};
use std::{
    fmt::Write as _,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

/// For text and attributes. Characters that XML cannot represent at all are dropped.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' | '\r' => out.push_str(&format!("&#{};", c as u32)),
            '\0'..='\x1f' | '\u{fffe}' | '\u{ffff}' => {}
            _ => out.push(c),
        }
    }
    out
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
    /// After decompression
    pub size: u64,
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
        file.read_exact(&mut h).context("not a flat package")?;
        ensure!(&h[..4] == b"xar!", "{} is not a flat package", path.display());
        let header = u16::from_be_bytes([h[4], h[5]]) as u64;
        let toc_len = u64::from_be_bytes(h[8..16].try_into()?);
        let file_len = file.metadata()?.len();
        let heap = header.checked_add(toc_len).filter(|h| *h <= file_len).context("truncated package")?;
        file.seek(SeekFrom::Start(header))?;
        let mut xml = String::new();
        ZlibDecoder::new((&file).take(toc_len)).take(256 << 20).read_to_string(&mut xml)?;
        ensure_shallow(&xml)?;
        let doc = roxmltree::Document::parse(&xml)?;
        let toc = doc.descendants().find(|n| n.has_tag_name("toc")).context("xar has no toc")?;
        let mut members = Vec::new();
        collect(toc, "", &mut members)?;
        for m in &members {
            let end = heap.checked_add(m.offset).and_then(|o| o.checked_add(m.length));
            ensure!(end.is_some_and(|e| e <= file_len), "truncated package: {} is incomplete", m.name);
        }
        Ok(Archive { file, heap, members })
    }

    pub fn read<'a>(&'a self, m: &Member) -> Result<Box<dyn Read + 'a>> {
        (&self.file).seek(SeekFrom::Start(self.heap + m.offset))?;
        let raw = (&self.file).take(m.length);
        Ok(if m.gzip {
            Box::new(ZlibDecoder::new(raw))
        } else {
            Box::new(raw)
        })
    }
}

/// Both roxmltree and `collect` recurse, so elements nested thousands deep would overflow the stack.
fn ensure_shallow(xml: &str) -> Result<()> {
    let (mut rest, mut depth) = (xml, 0usize);
    while let Some(at) = rest.find('<') {
        rest = &rest[at..];
        let opaque = [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>")]
            .into_iter()
            .find(|(start, _)| rest.starts_with(start));
        let len = if let Some((start, end)) = opaque {
            rest[start.len()..].find(end).map(|i| start.len() + i + end.len())
        } else {
            let mut quote = None;
            let end = rest.bytes().position(|b| {
                match quote {
                    Some(q) if q == b => quote = None,
                    None if b == b'"' || b == b'\'' => quote = Some(b),
                    _ => return quote.is_none() && b == b'>',
                }
                false
            });
            end.map(|i| i + 1)
        };
        let (tag, tail) = rest.split_at(len.context("malformed table of contents")?);
        if tag.starts_with("</") {
            depth = depth.saturating_sub(1);
        } else if opaque.is_none() && !tag.ends_with("/>") {
            depth += 1;
        }
        ensure!(depth <= 100, "directories in the package are nested too deeply");
        rest = tail;
    }
    Ok(())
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
        let mut name = child(f, "name").context("xar file without a name")?;
        // How Apple's xar stores a name that is not ASCII.
        if f.children().any(|c| c.has_tag_name("name") && c.attribute("enctype") == Some("base64")) {
            name = String::from_utf8(base64::engine::general_purpose::STANDARD.decode(name)?)?;
        }
        let name = format!("{prefix}{name}");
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
                size: num("size")?,
                gzip,
            });
        }
        collect(f, &format!("{name}/"), members)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_toc(toc: &str, declared: Option<u64>) -> tempfile::NamedTempFile {
        let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
        z.write_all(toc.as_bytes()).unwrap();
        let z = z.finish().unwrap();
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(b"xar!\0\x1c\0\x01").unwrap();
        f.write_all(&declared.unwrap_or(z.len() as u64).to_be_bytes()).unwrap();
        f.write_all(&[0; 12]).unwrap();
        f.write_all(&z).unwrap();
        f.write_all(b"heap").unwrap();
        f
    }

    fn file(name: &str, offset: u64, length: u64) -> String {
        format!("<file>{name}<data><offset>{offset}</offset><length>{length}</length><size>{length}</size></data></file>")
    }

    #[test]
    fn escape_makes_valid_xml() {
        let xml = format!("<a b=\"{0}\">{0}</a>", escape("<&>\"' \x01\t\n日本"));
        let doc = roxmltree::Document::parse(&xml).unwrap();
        assert_eq!(doc.root_element().attribute("b"), Some("<&>\"' \t\n日本"));
        assert_eq!(doc.root_element().text(), Some("<&>\"' \t\n日本"));
    }

    #[test]
    fn names_may_be_base64() {
        let f = with_toc(
            &format!("<xar><toc>{}</toc></xar>", file("<name enctype=\"base64\">w5xuw68=</name>", 0, 4)),
            None,
        );
        assert_eq!(Archive::open(f.path()).unwrap().members[0].name, "Ünï");
    }

    #[test]
    fn hostile_tables_of_contents_are_errors() {
        let nested = |filler: &str| format!("<xar><toc>{}</toc></xar>", format!("<file {filler}>").repeat(100_000));
        for filler in ["", "a=\"/>\"", "><!--></file>--", "><?></file>?", "><![CDATA[</file>]]"] {
            let e = Archive::open(with_toc(&nested(filler), None).path()).err().unwrap();
            assert!(e.to_string().contains("nested too deeply"), "{filler}: {e}");
        }
        for (offset, length) in [(0, 5), (5, 0), (u64::MAX, 1), (1, u64::MAX)] {
            let toc = format!("<xar><toc>{}</toc></xar>", file("<name>a</name>", offset, length));
            assert!(Archive::open(with_toc(&toc, None).path()).is_err(), "{offset} {length}");
        }
        assert!(Archive::open(with_toc("<xar><toc/></xar>", Some(u64::MAX)).path()).is_err());
    }
}
