pub fn initialize_desktop_workers() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        ngg::desktop_workers::initialize().unwrap();
    });
}
