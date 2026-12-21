fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/icon.ico");
        let _ = winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .compile();
    }
}
