use std::env;
use std::path::PathBuf;

fn libusb() -> pkg_config::Config {
    let mut config = pkg_config::Config::new();
    config.atleast_version("1.0.13");
    config
}

fn main() {
    println!("cargo:rerun-if-changed=uhubctl/uhubctl.c");

    let usb = libusb()
        .cargo_metadata(false)
        .probe("libusb-1.0")
        .expect("find libusb-1.0 development files with pkg-config");

    cc::Build::new()
        .file("uhubctl/uhubctl.c")
        .define("UHUBCTL_LIBRARY", None)
        .includes(&usb.include_paths)
        .std("c99")
        .compile("uhubctl");

    // Emit link flags for libusb after the static archive that uses them.
    libusb()
        .probe("libusb-1.0")
        .expect("emit libusb-1.0 linker flags");

    let bindings = bindgen::Builder::default()
        .header("uhubctl/uhubctl.h")
        .allowlist_function("uhubctl_.*")
        .allowlist_type("uhubctl_.*")
        .prepend_enum_name(false)
        .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()))
        .generate()
        .expect("generate bindings from uhubctl.h");

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    bindings
        .write_to_file(out_dir.join("bindings.rs"))
        .expect("write generated bindings");
}
