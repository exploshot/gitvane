use providers::transport::origin::InstanceOrigin;

#[test]
fn origin_equality_includes_port() {
    let standard = InstanceOrigin::parse("https://forge.example").expect("valid origin");
    let custom_port = InstanceOrigin::parse("https://forge.example:8443").expect("valid origin");

    assert_ne!(standard, custom_port);
}

#[test]
fn origin_equality_includes_base_path() {
    let root = InstanceOrigin::parse("https://forge.example").expect("valid origin");
    let nested = InstanceOrigin::parse("https://forge.example/forge").expect("valid origin");

    assert_ne!(root, nested);
}
