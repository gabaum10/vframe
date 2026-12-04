use std::ffi::OsString;

fn main() {
    vframe::install_panic_capture();
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    std::process::exit(vframe::run(&args));
}
