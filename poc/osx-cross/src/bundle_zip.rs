//! `ditto -c -k --keepParent`: a zip with the bundle on top, Unix modes and symlinks.
use anyhow::{Context, Result};
use std::{
    fs::{self, File},
    io::BufWriter,
    path::PathBuf,
};
use zip::{write::SimpleFileOptions, ZipWriter};

#[derive(clap::Args)]
pub struct ZipArgs {
    app: PathBuf,
    out: PathBuf,
}

pub fn run(a: ZipArgs) -> Result<()> {
    let mut zip = ZipWriter::new(BufWriter::new(File::create(&a.out)?));
    let top = a.app.file_name().and_then(|n| n.to_str()).context("the bundle has no usable name")?;
    for e in walkdir::WalkDir::new(&a.app).sort_by_file_name() {
        let e = e?;
        let meta = e.metadata()?;
        let rel = e.path().strip_prefix(&a.app)?;
        let mut name = top.to_string();
        for c in rel.components() {
            name.push('/');
            name.push_str(c.as_os_str().to_str().context("file name is not UTF-8")?);
        }
        let options = SimpleFileOptions::default()
            .unix_permissions(crate::pkg::mode_of(e.path(), &meta)? & 0o777)
            .large_file(meta.len() >= u32::MAX as u64);
        if meta.is_dir() {
            zip.add_directory(name, options)?;
        } else if meta.is_symlink() {
            zip.add_symlink(
                name,
                fs::read_link(e.path())?.to_str().context("link target is not UTF-8")?.replace('\\', "/"),
                options,
            )?;
        } else {
            zip.start_file(name, options)?;
            std::io::copy(&mut File::open(e.path())?, &mut zip)?;
        }
    }
    zip.finish()?;
    Ok(())
}
