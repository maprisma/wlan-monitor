fn main() {
    #[cfg(target_os = "windows")]
    {
        let mut res = winres::WindowsResource::new();
        res.set_icon("assets/app_icon.ico");
        res.set("ProductName", "Maprisma WLAN Monitor");
        res.set("FileDescription", "Maprisma WLAN Monitor");
        res.set("LegalCopyright", "MIT License - Uwe Bruckhaus");
        if let Err(e) = res.compile() {
            panic!("failed to compile Windows resource: {e}");
        }
    }
}
