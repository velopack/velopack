use anyhow::Result;
use clap::Parser;

mod bom;
mod bundle_zip;
mod notary;
mod pkg;
mod sign;
mod xar;

/// Host-independent replacements for the Apple tools that `vpk [osx] pack` shells out to.
#[derive(Parser)]
enum Cli {
    /// ditto -c -k --rsrc --keepParent --sequesterRsrc
    Zip(bundle_zip::ZipArgs),
    /// pkgbuild + productbuild (+ --sign)
    Pkg(pkg::PkgArgs),
    /// pkgutil --expand-full
    ExpandPkg(pkg::ExpandArgs),
    /// codesign
    Sign(sign::SignArgs),
    /// xcrun notarytool submit --wait
    Notarize(notary::NotarizeArgs),
    /// xcrun stapler staple
    Staple(sign::StapleArgs),
}

fn main() -> Result<()> {
    match Cli::parse() {
        Cli::Zip(a) => bundle_zip::run(a),
        Cli::Pkg(a) => pkg::run(a),
        Cli::ExpandPkg(a) => pkg::expand(a),
        Cli::Sign(a) => sign::sign(a),
        Cli::Notarize(a) => notary::notarize(a),
        Cli::Staple(a) => sign::staple(a),
    }
}
