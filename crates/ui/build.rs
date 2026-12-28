// Icons. assets/macime.res is made by tools/make-icons.ps1.
fn main() {
    let res = format!("{}/../../assets/macime.res", std::env::var("CARGO_MANIFEST_DIR").unwrap());
    println!("cargo:rerun-if-changed={res}");
    for bin in ["macime-server", "macime-settings"] {
        println!("cargo:rustc-link-arg-bin={bin}={res}");
    }
}
