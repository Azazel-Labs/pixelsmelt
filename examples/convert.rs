//! Turns any image into a KTX2, which holds all of it, or a PNG, to look at.
//!
//! `cargo run --release --example convert -- clouds.dds clouds.ktx2`

use std::error::Error;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(from), Some(to), None) = (args.next(), args.next(), args.next()) else {
        eprintln!("usage: convert IMAGE OUT.ktx2|OUT.png");
        std::process::exit(2);
    };
    let image = pixelsmelt::open(&from)?;
    let extension = std::path::Path::new(&to)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    let out = match extension.to_ascii_lowercase().as_str() {
        "ktx2" => image.to_ktx2()?,
        "png" => image.to_png()?,
        other => return Err(format!("no writing {other:?}, only ktx2 and png").into()),
    };
    std::fs::write(&to, &out)?;
    println!("{to}: {} bytes", out.len());
    Ok(())
}
