use std::fs;

const CAPABILITY_DIRECTORY: &str = "capabilities";
const CAPABILITY_FILE_COUNT: usize = 2;
const MAIN_WEBVIEW: &str = "main";

#[test]
fn preview_webview_cannot_inherit_main_webview_capabilities() {
    let files: Vec<_> = fs::read_dir(CAPABILITY_DIRECTORY)
        .expect("capability directory")
        .map(|entry| entry.expect("capability file").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "json"))
        .collect();
    assert_eq!(files.len(), CAPABILITY_FILE_COUNT);
    for file in files {
        let capability: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&file).expect("capability contents"))
                .expect("capability JSON");
        assert!(capability.get("windows").is_none(), "{} grants a whole window", file.display());
        let webviews = capability["webviews"].as_array().expect("webview scope");
        assert_eq!(webviews.len(), 1);
        assert_eq!(webviews[0].as_str(), Some(MAIN_WEBVIEW));
    }
}
