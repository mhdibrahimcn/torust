fn main() {
    println!("cargo:rerun-if-changed=../packaging/windows/torust.ico");
    // Build scripts run on the host: the Windows release and CI builds are
    // native, so this embeds the icon exactly when the target is Windows.
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../packaging/windows/torust.ico");
        res.compile().expect("embed the Windows icon");
    }
}
