use sha2::{Digest, Sha256};
use shared_errors::{Error, PreviewImageRefusal};
use shared_types::preview_images::{PreviewImageBlob, PreviewImagePin};
use shared_types::preview_services::PreviewPlanBuild;
use std::sync::Arc;
use store::guest_layer_cache::GuestLayerCache;
use workspace_runtime::agent_run_microvm::{BuilderWatch, LAYER_BUILD_DIRECTORY};
use workspace_runtime::preview_service_disk::{
    ServiceBuild, ServiceDiskSources, ServiceImage, build_once, service_disk_key,
    write_image_layouts,
};
use workspace_runtime::user_layers::remove_unfinished_builds;

const MANIFEST_TYPE: &str = "application/vnd.docker.distribution.manifest.v2+json";

fn held(cache: &GuestLayerCache, bytes: &[u8]) -> PreviewImageBlob {
    let blob = PreviewImageBlob {
        digest: format!("{:x}", Sha256::digest(bytes)),
        bytes: bytes.len() as u64,
    };
    let staging = cache.staging(&blob.digest).expect("staging");
    let source = staging.path().join("blob");
    std::fs::write(&source, bytes).expect("download");
    cache.install_preview_blob(&blob, &source).expect("install");
    blob
}

#[test]
fn downloaded_images_become_one_layout_per_service_and_changed_content_is_refused() {
    let data = tempfile::tempdir().expect("data");
    let cache = GuestLayerCache::new(data.path()).expect("cache");
    let manifest = held(&cache, format!("{{\"mediaType\":\"{MANIFEST_TYPE}\"}}").as_bytes());
    let config = held(&cache, b"{}");
    let layer = held(&cache, b"layer content");
    let pin = PreviewImagePin {
        image: "postgres:16".to_owned(),
        architecture: "arm64".to_owned(),
        digest: manifest.digest.clone(),
        manifest: manifest.clone(),
        config: config.clone(),
        layers: vec![layer.clone()],
    };
    let images = ["db", "replica"]
        .map(|service| ServiceImage { service: service.to_owned(), pin: pin.clone() });
    let root = tempfile::tempdir().expect("builder share");
    write_image_layouts(&cache, root.path(), &images).expect("layouts");
    for service in ["db", "replica"] {
        let layout = root.path().join("images").join(service);
        let index: serde_json::Value =
            serde_json::from_slice(&std::fs::read(layout.join("index.json")).expect("index"))
                .expect("index JSON");
        assert_eq!(index["manifests"][0]["mediaType"], MANIFEST_TYPE);
        assert_eq!(index["manifests"][0]["digest"], format!("sha256:{}", manifest.digest));
        for blob in [&manifest, &config, &layer] {
            let copied =
                std::fs::read(layout.join("blobs/sha256").join(&blob.digest)).expect("blob");
            assert_eq!(format!("{:x}", Sha256::digest(copied)), blob.digest);
        }
    }
    let mut reordered = images.clone();
    reordered.reverse();
    assert_eq!(service_disk_key(&images, "image"), service_disk_key(&reordered, "image"));
    assert_ne!(service_disk_key(&images, "image"), service_disk_key(&images, "newer image"));

    let mut forged = images[0].clone();
    forged.pin.layers[0].bytes += 1;
    let root = tempfile::tempdir().expect("second share");
    let refused = write_image_layouts(&cache, root.path(), &[forged]).expect_err("wrong size");
    assert!(matches!(
        refused,
        Error::PreviewImage { refusal: PreviewImageRefusal::DigestMismatch, .. }
    ));
}

#[test]
fn a_build_is_stopped_by_the_person_and_by_too_much_output() {
    let folder = tempfile::tempdir().expect("folder");
    std::fs::write(folder.path().join("layer.squashfs"), [1_u8; 16]).expect("output");
    let watch = |limit, stop: bool| BuilderWatch {
        folder: folder.path().to_path_buf(),
        limit,
        stopped: Arc::new(move || stop),
    };
    watch(16, false).check().expect("within the limit");
    assert!(watch(15, false).check().is_err());
    assert!(matches!(watch(16, true).check(), Err(Error::PreviewStartStopped)));
}

#[test]
fn an_unfinished_build_is_removed_only_while_nothing_builds() {
    let data = tempfile::tempdir().expect("data");
    let builds = data.path().join(LAYER_BUILD_DIRECTORY);
    std::fs::create_dir_all(builds.join("left")).expect("leftover");
    let cache = GuestLayerCache::new(data.path()).expect("cache");
    let running = cache.fetch_operation().expect("operation");
    remove_unfinished_builds(data.path()).expect("sweep");
    assert!(builds.exists());
    drop(running);
    remove_unfinished_builds(data.path()).expect("sweep");
    assert!(!builds.exists());
}

#[test]
fn services_with_the_same_definition_are_built_once() {
    let build = |service: &str, target: Option<&str>| ServiceBuild {
        service: service.to_owned(),
        same: Vec::new(),
        build: PreviewPlanBuild {
            context: ".".to_owned(),
            dockerfile: "Dockerfile".to_owned(),
            args: Vec::new(),
            target: target.map(str::to_owned),
            bases: Vec::new(),
        },
        bases: Vec::new(),
    };
    let once = build_once(vec![build("api", None), build("tool", Some("t")), build("job", None)]);
    let named: Vec<_> = once.iter().map(|held| (held.service.as_str(), &held.same[..])).collect();
    assert_eq!(named, [("api", &["job".to_owned()][..]), ("tool", &[][..])]);
}

#[test]
fn a_built_disk_is_reused_only_by_the_pull_request_that_built_it() {
    let workspace = tempfile::tempdir().expect("workspace");
    std::fs::write(workspace.path().join("Dockerfile"), "FROM scratch\n").expect("context");
    let key = |cache_key: &str, builds: Vec<ServiceBuild>| {
        let sources = ServiceDiskSources {
            images: Vec::new(),
            bases: Vec::new(),
            builds,
            tunnels: Vec::new(),
            cache_key: cache_key.to_owned(),
            workspace: workspace.path().to_path_buf(),
            output: Arc::new(|_: &[u8]| {}),
        };
        sources.content_key("same content").expect("key")
    };
    let build = || {
        vec![ServiceBuild {
            service: "api".to_owned(),
            same: Vec::new(),
            build: PreviewPlanBuild {
                context: ".".to_owned(),
                dockerfile: "Dockerfile".to_owned(),
                args: Vec::new(),
                target: None,
                bases: Vec::new(),
            },
            bases: Vec::new(),
        }]
    };
    assert_eq!(key("one", build()), key("one", build()));
    assert_ne!(key("one", build()), key("other", build()));
    assert_eq!(key("one", Vec::new()), key("other", Vec::new()));
}
