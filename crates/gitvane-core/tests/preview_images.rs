use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener};
use std::sync::{Arc, Mutex};

use gitvane_core::preview_images::PreviewImages;
use providers::egress::Resolver;
use providers::oci_images::{
    ImageSession, OciImages, PublicRegistryTransport, RegistryRequest, RegistryResponse,
    RegistryTransport,
};
use sha2::{Digest, Sha256};
use shared_errors::{Error, PreviewImageRefusal};
use shared_types::microvm::GuestArchitecture;
use workspace_runtime::guest_layers::host_architecture;
use workspace_runtime::preview_images::PreviewImagePlan;

const IMAGE: &str = "registry.example.com/team/db:1";
const REGISTRY: &str = "registry.example.com";
const CDN: &str = "cdn.example.com";
const TOKEN: &str = "anonymous-token";
const LAYER: &[u8] = b"layer bytes";

struct Answer {
    status: &'static str,
    header: Option<String>,
    body: Vec<u8>,
}

fn found(body: Vec<u8>) -> Answer {
    Answer { status: "200 OK", header: None, body }
}

type Routes = Arc<Mutex<HashMap<String, Answer>>>;

struct StandIn {
    origin: String,
    routes: Routes,
    bearer_outside_registry: Arc<Mutex<bool>>,
}

impl StandIn {
    fn start() -> Arc<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let origin = format!("http://{}", listener.local_addr().expect("address"));
        let routes = Routes::default();
        let bearer_outside_registry = Arc::new(Mutex::new(false));
        let (served, leaked) = (Arc::clone(&routes), Arc::clone(&bearer_outside_registry));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.expect("connection");
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut first = String::new();
                reader.read_line(&mut first).expect("request line");
                let path = first.split(' ').nth(1).expect("path").to_owned();
                let mut signed = false;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).expect("header") == 0 || line == "\r\n" {
                        break;
                    }
                    signed |= line.to_ascii_lowercase().starts_with("authorization:");
                }
                if signed && !path.starts_with(&format!("/{REGISTRY}/")) {
                    *leaked.lock().expect("leak flag") = true;
                }
                let routes = served.lock().expect("routes");
                let path = path.split('?').next().expect("route");
                let needs_token = path.starts_with(&format!("/{REGISTRY}/v2/")) && !signed;
                let challenge = Answer {
                    status: "401 Unauthorized",
                    header: Some(format!(
                        "WWW-Authenticate: Bearer realm=\"https://{REGISTRY}/token\",service=\"r\""
                    )),
                    body: Vec::new(),
                };
                let missing = Answer { status: "404 Not Found", header: None, body: Vec::new() };
                let answer =
                    if needs_token { &challenge } else { routes.get(path).unwrap_or(&missing) };
                let header =
                    answer.header.as_ref().map(|line| format!("{line}\r\n")).unwrap_or_default();
                let head = format!(
                    "HTTP/1.1 {}\r\nContent-Length: {}\r\n{header}Connection: close\r\n\r\n",
                    answer.status,
                    answer.body.len()
                );
                stream.write_all(head.as_bytes()).expect("head");
                stream.write_all(&answer.body).expect("body");
            }
        });
        Arc::new(Self { origin, routes, bearer_outside_registry })
    }

    fn serve(&self, path: String, answer: Answer) {
        self.routes.lock().expect("routes").insert(path, answer);
    }
}

impl RegistryTransport for StandIn {
    fn get<'a>(&'a self, request: RegistryRequest<'a>) -> RegistryResponse<'a> {
        Box::pin(async move {
            let url = request.url;
            let host = url.host_str().expect("host");
            let client = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .build()
                .expect("client");
            let mut builder = client.get(format!("{}/{host}{}", self.origin, url.path()));
            if let Some(token) = request.bearer {
                builder = builder.bearer_auth(token);
            }
            builder.send().await.map_err(|_| PreviewImageRefusal::Unreachable)
        })
    }
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn architecture() -> &'static str {
    match host_architecture().expect("supported host") {
        GuestArchitecture::Aarch64 => "arm64",
        GuestArchitecture::X86_64 => "amd64",
    }
}

fn publish(server: &StandIn, architecture: &str, layer: &[u8]) {
    let base = format!("/{REGISTRY}/v2/team/db");
    let config = format!(r#"{{"os":"linux","architecture":"{architecture}"}}"#).into_bytes();
    let manifest = format!(
        r#"{{"config":{{"digest":"sha256:{}","size":{}}},"layers":[{{"digest":"sha256:{}","size":{}}}]}}"#,
        digest(&config),
        config.len(),
        digest(layer),
        layer.len()
    )
    .into_bytes();
    let index = format!(
        r#"{{"manifests":[{{"digest":"sha256:{}","size":{},"platform":{{"os":"linux","architecture":"{architecture}"}}}}]}}"#,
        digest(&manifest),
        manifest.len()
    )
    .into_bytes();
    server.serve(
        format!("/{REGISTRY}/token"),
        found(format!(r#"{{"token":"{TOKEN}"}}"#).into_bytes()),
    );
    server.serve(format!("{base}/manifests/1"), found(index));
    server.serve(format!("{base}/manifests/sha256:{}", digest(&manifest)), found(manifest));
    server.serve(format!("{base}/blobs/sha256:{}", digest(&config)), found(config));
    server.serve(
        format!("{base}/blobs/sha256:{}", digest(layer)),
        Answer {
            status: "307 Temporary Redirect",
            header: Some(format!("Location: https://{CDN}/layer")),
            body: Vec::new(),
        },
    );
    server.serve(format!("/{CDN}/layer"), found(layer.to_vec()));
}

fn plan() -> PreviewImagePlan {
    PreviewImagePlan {
        key: "repository/provider/pull/revision".to_owned(),
        state_sha256: None,
        proposal_sha256: digest(b"proposal"),
        configuration_approved: true,
        images: BTreeMap::from([(IMAGE.to_owned(), BTreeSet::from(["db".to_owned()]))]),
        services: Vec::new(),
        start_script: None,
        secrets: Vec::new(),
    }
}

fn refusal<T>(outcome: shared_errors::Result<T>) -> PreviewImageRefusal {
    match outcome.err().expect("refused") {
        Error::PreviewImage { refusal, .. } => refusal,
        other => panic!("unexpected error: {other}"),
    }
}

fn hosts() -> Vec<String> {
    vec![REGISTRY.to_owned(), CDN.to_owned()]
}

#[tokio::test]
async fn downloads_after_approval_and_names_a_new_host() {
    let server = StandIn::start();
    publish(&server, architecture(), LAYER);
    let directory = tempfile::tempdir().expect("directory");
    let images = PreviewImages::new(directory.path(), OciImages::new(server.clone()));
    let plan = plan();
    assert_eq!(refusal(images.fetch(&plan, None).await), PreviewImageRefusal::NotApproved);
    let shown = images.state(&plan).await.expect("state");
    assert_eq!(shown.hosts, [REGISTRY]);
    images.approve(&plan, &shown.approval_sha256).await.expect("approve");
    assert_eq!(
        refusal(images.fetch(&plan, None).await),
        PreviewImageRefusal::HostNotApproved { host: CDN.to_owned() }
    );
    let earlier = shown.approval_sha256;
    let shown = images.state(&plan).await.expect("state");
    assert!(!shown.approved && !shown.complete());
    assert!(shown.images[0].digest.is_some());
    assert_eq!(shown.hosts, [CDN, REGISTRY]);
    assert!(matches!(images.approve(&plan, &earlier).await, Err(Error::PreviewProposalStale)));
    images.approve(&plan, &shown.approval_sha256).await.expect("approve");
    let fetched = images.fetch(&plan, None).await.expect("fetch");
    assert!(fetched.complete());
    assert_eq!(fetched.images.len(), 1);
    assert!(!*server.bearer_outside_registry.lock().expect("leak flag"));
}

#[tokio::test]
async fn a_tag_that_points_elsewhere_drops_the_approval() {
    let server = StandIn::start();
    publish(&server, architecture(), LAYER);
    let directory = tempfile::tempdir().expect("directory");
    let images = PreviewImages::new(directory.path(), OciImages::new(server.clone()));
    let plan = plan();
    let approve = || async {
        let shown = images.state(&plan).await.expect("state");
        images.approve(&plan, &shown.approval_sha256).await.expect("approve");
    };
    approve().await;
    assert!(images.fetch(&plan, None).await.is_err());
    approve().await;
    images.fetch(&plan, None).await.expect("fetch");
    publish(&server, architecture(), b"another layer");
    assert_eq!(refusal(images.fetch(&plan, None).await), PreviewImageRefusal::TagMoved);
    let shown = images.state(&plan).await.expect("state");
    assert!(!shown.approved && !shown.complete());
}

#[tokio::test]
async fn a_redirect_cannot_offer_a_wildcard_or_an_address_for_approval() {
    let server = StandIn::start();
    publish(&server, architecture(), LAYER);
    let blob = format!("/{REGISTRY}/v2/team/db/blobs/sha256:{}", digest(LAYER));
    let directory = tempfile::tempdir().expect("directory");
    let images = PreviewImages::new(directory.path(), OciImages::new(server.clone()));
    let plan = plan();
    let shown = images.state(&plan).await.expect("state");
    images.approve(&plan, &shown.approval_sha256).await.expect("approve");
    for host in ["*.example.com", "127.0.0.1"] {
        let header = Some(format!("Location: https://{host}/layer"));
        let status = "307 Temporary Redirect";
        server.serve(blob.clone(), Answer { status, header, body: Vec::new() });
        assert_eq!(
            refusal(images.fetch(&plan, None).await),
            PreviewImageRefusal::NotPublic { host: host.to_owned() }
        );
        assert_eq!(images.state(&plan).await.expect("state").hosts, [REGISTRY]);
    }
}

#[tokio::test]
async fn content_that_does_not_match_its_digest_is_refused() {
    let server = StandIn::start();
    publish(&server, architecture(), LAYER);
    server.serve(format!("/{CDN}/layer"), found(b"other bytes".to_vec()));
    let hosts = hosts();
    let session = ImageSession::new(IMAGE, &hosts).expect("session");
    let registry = OciImages::new(server.clone());
    let resolved = registry.resolve(&session, architecture()).await.expect("resolve");
    let layer = resolved.pin.layers.first().expect("layer");
    let directory = tempfile::tempdir().expect("directory");
    let cache = store::guest_layer_cache::GuestLayerCache::new(directory.path()).expect("cache");
    let staging = cache.staging(&layer.digest).expect("staging");
    assert_eq!(
        refusal(registry.download(&session, layer, &staging).await),
        PreviewImageRefusal::DigestMismatch
    );
}

#[tokio::test]
async fn an_image_without_this_architecture_is_refused_by_name() {
    let server = StandIn::start();
    publish(&server, "s390x", LAYER);
    let hosts = hosts();
    let session = ImageSession::new(IMAGE, &hosts).expect("session");
    let outcome = OciImages::new(server.clone()).resolve(&session, architecture()).await;
    assert_eq!(
        refusal(outcome),
        PreviewImageRefusal::Architecture { architecture: format!("linux/{}", architecture()) }
    );
}

#[derive(Clone)]
struct PrivateAddress;

impl Resolver for PrivateAddress {
    fn resolve(&self, _host: &str) -> shared_errors::Result<Vec<IpAddr>> {
        Ok(vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1))])
    }

    fn duplicate(&self) -> Arc<dyn Resolver + Send + Sync> {
        Arc::new(self.clone())
    }
}

#[tokio::test]
async fn a_registry_on_a_private_address_is_refused() {
    let transport = PublicRegistryTransport::new(Arc::new(PrivateAddress));
    let hosts = hosts();
    let session = ImageSession::new(IMAGE, &hosts).expect("session");
    let outcome = OciImages::new(Arc::new(transport)).resolve(&session, architecture()).await;
    assert_eq!(refusal(outcome), PreviewImageRefusal::NotPublic { host: REGISTRY.to_owned() });
}
