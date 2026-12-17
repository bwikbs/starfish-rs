//! A C program against `include/starfish.h` and the shared library.

use std::process::Command;

#[test]
fn a_c_program_embeds_the_engine() {
    let here = env!("CARGO_MANIFEST_DIR");
    // `cargo test` leaves the library next to the test program.
    let test = std::env::current_exe().unwrap();
    let libs = test.parent().unwrap();
    let program = test.with_extension("embed");
    let compiled = Command::new("cc")
        .args(["-std=c99", "-Wall", "-Wextra", "-pedantic", "-Werror"])
        .arg(format!("-I{here}/include"))
        .arg(format!("{here}/tests/embed.c"))
        .arg("-o")
        .arg(&program)
        .arg(format!("-L{}", libs.display()))
        .arg(format!("-Wl,-rpath,{}", libs.display()))
        .arg("-lstarfish_c")
        .status()
        .unwrap();
    assert!(compiled.success());
    // shortcut: the library's file name is the same with and without features,
    // so after a switch Cargo may leave the other build's; the program asks it.
    let ran = Command::new(&program).status().unwrap();
    assert!(ran.success());
    std::fs::remove_file(&program).unwrap();
}
