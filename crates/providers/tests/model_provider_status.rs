use providers::model_provider_status::endpoint_allowed;

#[test]
fn endpoint_probe_only_accepts_https_loopback_authorities() {
    let cases = [
        ("https://localhost:11434/", true),
        ("https://127.0.0.1:11434/", true),
        ("https://[::1]:11434/", true),
        ("http://localhost:11434/", false),
        ("https://example.com/", false),
        ("https://127.0.0.2/", true),
        ("https://169.254.169.254/", false),
        ("https://localhost.evil.test/", false),
        ("https://user@localhost/", false),
    ];
    assert!(cases.len() >= 9);
    for (url, expected) in cases {
        assert_eq!(endpoint_allowed(url), expected, "{url}");
    }
}
