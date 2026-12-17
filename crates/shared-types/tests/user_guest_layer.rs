use shared_types::user_guest_layer::UserLayerBuildRequest;

fn packages_request() -> UserLayerBuildRequest {
    UserLayerBuildRequest {
        name: "my-tools".to_owned(),
        packages: vec!["gitMinimal".to_owned(), "python3Packages.requests".to_owned()],
        flake_ref: None,
    }
}

#[test]
fn package_source_accepts_distinct_nixpkgs_attributes() {
    packages_request().validate().expect("valid package source");
}

#[test]
fn flake_source_accepts_pinned_nixpkgs_alias() {
    let request = UserLayerBuildRequest {
        name: "flake-tools".to_owned(),
        packages: Vec::new(),
        flake_ref: Some("nixpkgs#ripgrep".to_owned()),
    };
    request.validate().expect("valid flake source");
}

#[test]
fn source_requires_exactly_one_selector() {
    let mut request = packages_request();
    request.flake_ref = Some("nixpkgs#ripgrep".to_owned());
    assert!(request.validate().is_err());
    request.packages.clear();
    request.flake_ref = None;
    assert!(request.validate().is_err());
}

#[test]
fn request_rejects_path_and_command_injection() {
    let mut request = packages_request();
    request.name = "../outside".to_owned();
    assert!(request.validate().is_err());
    request.name = "my-tools".to_owned();
    request.packages[0] = "git; touch /tmp/outside".to_owned();
    assert!(request.validate().is_err());
    request.packages.clear();
    request.flake_ref = Some("path:../../outside".to_owned());
    assert!(request.validate().is_err());
    request.flake_ref = Some("github:example/tools#default".to_owned());
    assert!(request.validate().is_err());
    request.flake_ref = Some("nixpkgs#".to_owned());
    assert!(request.validate().is_err());
}

#[test]
fn rejection_names_the_offending_field() {
    let mut request = packages_request();
    request.name = "Bad Name".to_owned();
    assert!(request.validate().expect_err("name").to_string().contains("layer name"));
    request.name = "my-tools".to_owned();
    request.packages.clear();
    assert!(request.validate().expect_err("source").to_string().contains("flake reference"));
    request.packages = vec!["git;".to_owned()];
    assert!(request.validate().expect_err("package").to_string().contains("Nixpkgs attribute"));
    request.packages.clear();
    request.flake_ref = Some("github:example/tools".to_owned());
    assert!(request.validate().expect_err("flake").to_string().contains("nixpkgs#"));
}
