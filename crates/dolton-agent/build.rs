//! On macOS the library of the search model (`recall`) uses a function of the compiler's
//! own runtime (`___isPlatformVersionAtLeast`). A release build does not link that runtime
//! by itself, so it is named here.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let found = std::process::Command::new("clang")
        .arg("--print-file-name=libclang_rt.osx.a")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|p| std::path::Path::new(p).is_file());
    if let Some(runtime) = found {
        println!("cargo:rustc-link-arg={runtime}");
    }
}
