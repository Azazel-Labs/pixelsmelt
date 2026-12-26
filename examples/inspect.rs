//! Says what's in image files.
//!
//! `cargo run --release --example inspect -- picture.png texture.dds`

use std::time::{Duration, Instant};

use pixelsmelt::{Info, Loader};

fn main() {
    let files: Vec<String> = std::env::args().skip(1).collect();
    if files.is_empty() {
        eprintln!("usage: inspect FILE...");
        std::process::exit(2);
    }
    let mut failed = false;
    for file in files {
        match Loader::new().probe_file(&file) {
            Ok(info) => {
                describe(&file, &info);
                let start = Instant::now();
                match pixelsmelt::open(&file) {
                    Ok(image) => {
                        let ms = start.elapsed().as_secs_f64() * 1000.0;
                        let whole = if image.is_whole() {
                            ""
                        } else {
                            ", but the file is cut short"
                        };
                        println!("  read in {ms:.1} ms, alpha {:?}{whole}", image.transparency());
                    }
                    Err(e) => {
                        failed = true;
                        println!("  can't be read: {e}");
                    }
                }
            }
            Err(e) => {
                failed = true;
                println!("{e}");
            }
        }
    }
    if failed {
        std::process::exit(1);
    }
}

fn describe(file: &str, info: &Info) {
    let s = info.shape;
    let kind = info.kind.map(|k| k.to_string()).unwrap_or_default();
    println!("{file}: {kind}, {} ({})", info.format, info.stored);
    print!("  {} by {}", s.width, s.height);
    for (n, what) in [
        (s.depth, "slices"),
        (s.levels, "mipmap levels"),
        (s.layers, "layers"),
        (s.faces, "faces"),
    ] {
        if n > 1 {
            print!(", {n} {what}");
        }
    }
    println!(", {} bytes", info.bytes());
    if let Some(a) = &info.animation {
        let plays = a.plays.map_or("for ever".to_owned(), |n| format!("{n} times"));
        let known = if a.declared { "" } else { " (a guess)" };
        println!(
            "  {} frames over {:.2} s{known}, playing {plays}",
            s.frames,
            seconds(a.duration())
        );
    }
    println!(
        "  {:?}, {:?}, {:?}",
        info.alpha, info.color.transfer, info.color.primaries
    );
    if info.pages > 1 {
        println!("  page {} of {}", info.page + 1, info.pages);
    }
    for (key, value) in &info.tags {
        println!("  {key}: {value}");
    }
}

fn seconds(d: Duration) -> f64 {
    d.as_secs_f64()
}
