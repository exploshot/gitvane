use shared_types::preview::PreviewRejection;
use shared_types::preview_backend::PreviewBackend;

#[test]
fn the_backend_takes_https_or_localhost_and_a_plain_variable() {
    let kept = PreviewBackend::parse(" https://api.example.test/ ", "API_URL").unwrap();
    assert_eq!(kept.address, "https://api.example.test");
    assert_eq!(kept.validate(), Ok(()));
    let local = ["http://localhost:5000/api", "http://127.0.0.1:80", "http://[::1]:8080"];
    assert!(local.len() >= 3);
    for address in local {
        assert!(PreviewBackend::parse(address, "NUXT_PUBLIC_API").is_ok(), "{address}");
    }
    let addresses = ["http://api.example.test", "ftp://localhost", "https://u:p@example.test"];
    assert!(addresses.len() >= 3);
    for address in addresses {
        let refused = PreviewBackend::parse(address, "API_URL");
        assert_eq!(refused, Err(PreviewRejection::InvalidBackendAddress), "{address}");
    }
    let names = [
        "PATH",
        "path",
        "NODE_OPTIONS",
        "LD_PRELOAD",
        "DYLD_INSERT_LIBRARIES",
        "HTTPS_PROXY",
        "no_proxy",
        "SSL_CERT_FILE",
        "NODE_EXTRA_CA_CERTS",
        "REQUESTS_CA_BUNDLE",
        "BASH_ENV",
        "npm_config_registry",
        "1API",
        "API-URL",
        "API=1",
        "",
    ];
    assert!(names.len() >= 16);
    for name in names {
        let refused = PreviewBackend::parse("https://api.example.test", name);
        assert_eq!(refused, Err(PreviewRejection::InvalidBackendVariable), "{name}");
    }
}
