use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let icon = std::path::Path::new(&manifest).join("../../assets/icon.ico");

    let mut resource = winresource::WindowsResource::new();
    resource.set_icon(icon.to_str().expect("icon path is UTF-8"));
    resource.set("FileDescription", "discforge");
    resource.set("ProductName", "discforge");
    resource.set("FileVersion", env!("CARGO_PKG_VERSION"));
    resource.set("ProductVersion", env!("CARGO_PKG_VERSION"));

    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("aarch64") {
        let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
        let windres = std::env::var("WINDRES").unwrap_or_else(|_| "llvm-windres".to_owned());
        let windows_host = std::env::var("HOST")
            .map(|host| host.contains("windows"))
            .unwrap_or(false);

        let wrapper = if windows_host {
            let wrapper = out_dir.join("aarch64-windres.bat");
            fs::write(
                &wrapper,
                format!("@echo off\r\n\"{windres}\" --target=aarch64-w64-mingw32 %*\r\n"),
            )
            .expect("write ARM64 windres wrapper");
            wrapper
        } else {
            let wrapper = out_dir.join("aarch64-windres");
            fs::write(
                &wrapper,
                format!("#!/bin/sh\nexec \"{windres}\" --target=aarch64-w64-mingw32 \"$@\"\n"),
            )
            .expect("write ARM64 windres wrapper");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut permissions = fs::metadata(&wrapper)
                    .expect("stat ARM64 windres wrapper")
                    .permissions();
                permissions.set_mode(0o755);
                fs::set_permissions(&wrapper, permissions).expect("chmod ARM64 windres wrapper");
            }
            wrapper
        };

        resource.set_windres_path(wrapper.to_str().expect("wrapper path is UTF-8"));
    }

    if let Err(error) = resource.compile() {
        panic!("failed to embed Windows icon resource: {error}");
    }
}
