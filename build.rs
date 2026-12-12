fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "Transfer RSS");
        res.set("FileDescription", "Auto Transfer RSS for Rise of Kingdoms");
        res.compile().expect("Không biên dịch được Windows icon resource");
    }
}
