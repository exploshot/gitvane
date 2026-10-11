use gitvane_core::model_providers::{allowed_login_url, login_environment};
use shared_types::account_registry::AccountToolKind;
use std::ffi::OsString;
use std::path::Path;

#[test]
fn sign_in_url_allowlist_rejects_other_origins_and_credentials() {
    let allowed = [
        "https://claude.ai/oauth/authorize",
        "https://console.anthropic.com/login",
        "https://auth.openai.com/authorize",
        "https://chatgpt.com/auth/login",
    ];
    assert_eq!(allowed.len(), 4);
    assert!(allowed.iter().all(|url| allowed_login_url(url)));
    let rejected = [
        "http://claude.ai/login",
        "https://claude.ai.evil.example/login",
        "https://user@auth.openai.com/login",
        "https://auth.openai.com:444/login",
        "javascript:alert(1)",
    ];
    assert_eq!(rejected.len(), 5);
    assert!(rejected.iter().all(|url| !allowed_login_url(url)));
}

#[test]
fn login_environment_contains_only_path_and_profile_scoped_values() {
    let profile = Path::new("/tmp/model-provider-profiles/account-1");
    for (tool, config_key) in
        [(AccountToolKind::ClaudeCode, "CLAUDE_CONFIG_DIR"), (AccountToolKind::Codex, "CODEX_HOME")]
    {
        let environment =
            login_environment(tool, profile, Path::new("/bin/sh")).expect("login environment");
        assert_eq!(environment.len(), 4);
        let keys = environment.iter().map(|(key, _)| key.as_os_str()).collect::<Vec<_>>();
        assert_eq!(
            keys,
            vec![
                std::ffi::OsStr::new("PATH"),
                std::ffi::OsStr::new("HOME"),
                std::ffi::OsStr::new("XDG_CONFIG_HOME"),
                std::ffi::OsStr::new(config_key),
            ]
        );
        for (key, value) in environment {
            if key == OsString::from("PATH") {
                assert_eq!(
                    std::env::split_paths(&value).next(),
                    Some(Path::new("/bin").to_path_buf())
                );
            } else {
                assert_eq!(value.as_os_str(), profile.as_os_str());
            }
        }
    }
}
