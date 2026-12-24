//! E172-M1: the locales of `intl/*.json`, deflated, as `[(name, &[u8])]` for `intl/mod.rs`.

use std::io::Write;
use std::path::Path;

fn main() {
    let out = std::env::var("OUT_DIR").unwrap();
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/intl");
    let mut files: Vec<_> = std::fs::read_dir("src/intl").unwrap().map(|f| f.unwrap().path()).collect();
    files.retain(|f| f.extension().is_some_and(|e| e == "json"));
    files.sort();
    let mut list = String::from("[");
    for file in files {
        let name = file.file_stem().unwrap().to_str().unwrap();
        let to = Path::new(&out).join(format!("{name}.z"));
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        z.write_all(&std::fs::read(&file).unwrap()).unwrap();
        std::fs::write(&to, z.finish().unwrap()).unwrap();
        list += &format!("({name:?}, include_bytes!({to:?}) as &[u8]),\n");
    }
    std::fs::write(Path::new(&out).join("locales.rs"), list + "]").unwrap();
}
