#![cfg(unix)]

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use providers_remote::{SshHostSpecsConfig, probe_host_specs};
use shared_errors::SshHostSpecsError;
use shared_types::remote_host_specs::{RemoteHostSpecs, RemoteHostSpecsRequest};

const SHIM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ssh-host-specs-shim.sh");
const NOT_EXECUTABLE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/not-executable");
const HOST: &str = "fixture.example.test";
const USER: &str = "fixture-user";
const PORT: u16 = 2222;
const DEADLINE: Duration = Duration::from_secs(15);
const FLOOD_DEADLINE: Duration = Duration::from_secs(3);
const FLOOD_BYTES: usize = 4_000_000;
const KNOWN_HOSTS: &str = "known_hosts";
const MODE_FILE: &str = "mode";
const STDOUT_FILE: &str = "stdout";
const FIXTURE_CPU_COUNT: u32 = 4;
const FIXTURE_MEM_TOTAL_KIB: u64 = 16_384_000;
const FIXTURE_KERNEL: &str = "Linux 6.1.0 x86_64";
const HOST_SPECS_STDOUT_LIMIT: usize = 4 * 1024;
const TRANSPORT_FAILURE_CASE_COUNT: usize = 6;

struct Fixture {
    root: tempfile::TempDir,
    known_hosts: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("fixture root");
        std::os::unix::fs::symlink(SHIM, root.path().join("ssh-host-specs-shim.sh"))
            .expect("fixture ssh shim");
        let known_hosts = root.path().join(KNOWN_HOSTS);
        std::fs::write(&known_hosts, b"fixture key\n").expect("fixture known hosts");
        Self { root, known_hosts }
    }

    fn mode(&self, mode: &str) {
        std::fs::write(self.root.path().join(MODE_FILE), mode).expect("fixture mode");
    }

    fn stdout(&self, content: &str) {
        std::fs::write(self.root.path().join(STDOUT_FILE), content).expect("fixture stdout");
        self.mode("custom");
    }

    fn config(&self) -> SshHostSpecsConfig {
        SshHostSpecsConfig {
            ssh_binary: self.root.path().join("ssh-host-specs-shim.sh"),
            known_hosts: self.known_hosts.clone(),
            timeout: DEADLINE,
        }
    }

    fn spawned(&self) -> bool {
        self.root.path().join("argv").exists()
    }

    fn spawned_with_hardened_argv(&self) -> bool {
        let Ok(bytes) = std::fs::read(self.root.path().join("argv")) else {
            return false;
        };
        let argv = String::from_utf8_lossy(&bytes);
        argv.contains("StrictHostKeyChecking=yes") && argv.contains("BatchMode=yes")
    }
}

fn request() -> RemoteHostSpecsRequest {
    RemoteHostSpecsRequest::new(HOST.to_owned(), Some(USER.to_owned()), PORT)
        .expect("valid remote host specs request")
}

async fn probe(fixture: &Fixture) -> std::result::Result<RemoteHostSpecs, SshHostSpecsError> {
    probe_host_specs(fixture.config(), &request()).await
}

fn label(error: &SshHostSpecsError) -> &'static str {
    match error {
        SshHostSpecsError::InvalidRequest { .. } => "invalid-request",
        SshHostSpecsError::Io { .. } => "io",
        SshHostSpecsError::HostUnreachable => "host-unreachable",
        SshHostSpecsError::AuthenticationFailed => "authentication-failed",
        SshHostSpecsError::HostKeyUnverified => "host-key-unverified",
        SshHostSpecsError::HostTrustUnusable { .. } => "host-trust-unusable",
        SshHostSpecsError::SessionFailed { .. } => "session-failed",
        SshHostSpecsError::UnsupportedHost => "unsupported-host",
        SshHostSpecsError::Timeout => "timeout",
        SshHostSpecsError::CleanupTimeout => "cleanup-timeout",
        SshHostSpecsError::SupervisorStopped => "supervisor-stopped",
        SshHostSpecsError::MalformedOutput => "malformed-output",
        SshHostSpecsError::UnexpectedExit => "unexpected-exit",
        SshHostSpecsError::OutputTooLarge => "output-too-large",
    }
}

#[tokio::test]
async fn the_probe_parses_a_fixture_string_into_the_expected_specs() {
    let fixture = Fixture::new();
    fixture.stdout(&format!(
        "GITVANE_SPECS_V1\n{FIXTURE_CPU_COUNT}\n{FIXTURE_MEM_TOTAL_KIB}\n{FIXTURE_KERNEL}\n"
    ));
    let specs = match probe(&fixture).await {
        Ok(specs) => specs,
        Err(error) => panic!("a well-formed fixture failed to parse: {error:?}"),
    };
    assert_eq!(specs.cpu_count, FIXTURE_CPU_COUNT, "cpu count");
    assert_eq!(specs.total_memory_bytes, FIXTURE_MEM_TOTAL_KIB * 1024, "total memory bytes");
    assert_eq!(specs.os_kernel, FIXTURE_KERNEL, "os kernel string");
    assert!(fixture.spawned_with_hardened_argv(), "ssh was not invoked with hardened arguments");
}

#[tokio::test]
async fn configured_port_and_known_hosts_are_resolved_by_ssh() {
    let fixture = Fixture::new();
    fixture.stdout(&format!(
        "GITVANE_SPECS_V1\n{FIXTURE_CPU_COUNT}\n{FIXTURE_MEM_TOTAL_KIB}\n{FIXTURE_KERNEL}\n"
    ));
    let request = RemoteHostSpecsRequest::new(
        HOST.to_owned(),
        Some(USER.to_owned()),
        shared_types::remote_connect::SSH_CONFIG_PORT,
    )
    .expect("configured port request");
    probe_host_specs(fixture.config(), &request).await.expect("host specs");
    let bytes = std::fs::read(fixture.root.path().join("argv")).expect("ssh arguments");
    let arguments: Vec<_> =
        bytes.split(|byte| *byte == 0).filter(|part| !part.is_empty()).collect();
    assert!(!arguments.iter().any(|argument| *argument == &b"-p"[..]));
    assert!(!arguments.iter().any(|argument| argument.starts_with(b"UserKnownHostsFile=")));
}

#[tokio::test]
async fn a_valid_response_at_the_stdout_limit_is_accepted() {
    let fixture = Fixture::new();
    let prefix =
        format!("GITVANE_SPECS_V1\n{FIXTURE_CPU_COUNT}\n{FIXTURE_MEM_TOTAL_KIB}\n{FIXTURE_KERNEL}");
    let padding = " ".repeat(HOST_SPECS_STDOUT_LIMIT - prefix.len() - "\n".len());
    let response = format!("{prefix}{padding}\n");
    assert_eq!(response.len(), HOST_SPECS_STDOUT_LIMIT);
    fixture.stdout(&response);
    let specs = probe(&fixture).await.expect("a response at the limit is valid");
    assert_eq!(specs.cpu_count, FIXTURE_CPU_COUNT);
    assert_eq!(specs.total_memory_bytes, FIXTURE_MEM_TOTAL_KIB * 1024);
    assert_eq!(specs.os_kernel, FIXTURE_KERNEL);
}

#[tokio::test]
async fn an_untrusted_known_hosts_path_is_refused_as_host_trust_unusable() {
    let fixture = Fixture::new();
    let mut config = fixture.config();
    config.known_hosts = PathBuf::from("relative/known_hosts");
    let outcome = probe_host_specs(config, &request()).await;
    let Err(error) = outcome else {
        panic!("a relative known_hosts path was accepted");
    };
    let SshHostSpecsError::HostTrustUnusable { .. } = error else {
        panic!("a relative known_hosts path collapsed into {error:?}");
    };
    assert!(!fixture.spawned(), "an untrusted known_hosts path spawned an ssh process");
}

#[tokio::test]
async fn an_absent_known_hosts_file_in_a_shared_directory_is_refused_before_spawn() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new();
    let shared = fixture.root.path().join("shared");
    std::fs::create_dir(&shared).expect("shared directory");
    std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o1777))
        .expect("sticky permissions");
    let mut config = fixture.config();
    config.known_hosts = shared.join(KNOWN_HOSTS);
    let outcome = probe_host_specs(config, &request()).await;
    assert!(matches!(outcome, Err(SshHostSpecsError::HostTrustUnusable { .. })));
    assert!(!fixture.spawned(), "untrusted path created an ssh process");
}

#[tokio::test]
async fn a_missing_header_is_reported_as_malformed_output() {
    let fixture = Fixture::new();
    fixture.mode("malformed");
    let Err(error) = probe(&fixture).await else {
        panic!("a missing header produced a parsed result");
    };
    let SshHostSpecsError::MalformedOutput = error else {
        panic!("a missing header collapsed into {error:?}");
    };
}

#[tokio::test]
async fn an_extra_trailing_line_is_reported_as_malformed_output() {
    let fixture = Fixture::new();
    fixture.stdout("GITVANE_SPECS_V1\n4\n16384\nLinux\nunexpected\n");
    let Err(error) = probe(&fixture).await else {
        panic!("an extra trailing line produced a parsed result");
    };
    let SshHostSpecsError::MalformedOutput = error else {
        panic!("an extra trailing line collapsed into {error:?}");
    };
}

#[tokio::test]
async fn oversized_stdout_is_reported_after_the_child_exits() {
    let fixture = Fixture::new();
    std::fs::write(fixture.root.path().join(STDOUT_FILE), vec![b'x'; FLOOD_BYTES])
        .expect("oversized stdout fixture");
    fixture.mode("custom");
    let mut config = fixture.config();
    config.timeout = FLOOD_DEADLINE;
    let outcome = probe_host_specs(config, &request()).await;
    assert!(matches!(&outcome, Err(SshHostSpecsError::OutputTooLarge)), "{outcome:?}");
}

#[tokio::test]
async fn oversized_stdout_with_an_inherited_pipe_reports_size_after_child_exit() {
    let fixture = Fixture::new();
    std::fs::write(fixture.root.path().join(STDOUT_FILE), vec![b'x'; FLOOD_BYTES])
        .expect("oversized stdout fixture");
    fixture.mode("inherited_stdout");
    let mut config = fixture.config();
    config.timeout = FLOOD_DEADLINE;
    let outcome = probe_host_specs(config, &request()).await;
    assert!(matches!(&outcome, Err(SshHostSpecsError::OutputTooLarge)), "{outcome:?}");
}

#[tokio::test]
async fn oversized_stderr_is_reported_after_the_child_exits() {
    let fixture = Fixture::new();
    std::fs::write(
        fixture.root.path().join(STDOUT_FILE),
        format!(
            "GITVANE_SPECS_V1\n{FIXTURE_CPU_COUNT}\n{FIXTURE_MEM_TOTAL_KIB}\n{FIXTURE_KERNEL}\n"
        ),
    )
    .expect("valid stdout fixture");
    fixture.mode("overflow_stderr");
    let mut config = fixture.config();
    config.timeout = FLOOD_DEADLINE;
    let outcome = probe_host_specs(config, &request()).await;
    assert!(matches!(&outcome, Err(SshHostSpecsError::OutputTooLarge)), "{outcome:?}");
}

#[tokio::test]
async fn a_non_numeric_cpu_count_is_reported_as_malformed_output() {
    let fixture = Fixture::new();
    fixture.stdout("GITVANE_SPECS_V1\nfour\n16384\nLinux\n");
    let Err(error) = probe(&fixture).await else {
        panic!("a non-numeric cpu count produced a parsed result");
    };
    let SshHostSpecsError::MalformedOutput = error else {
        panic!("a non-numeric cpu count collapsed into {error:?}");
    };
}

#[tokio::test]
async fn typed_failures_stay_distinguishable_across_transport_and_remote_causes() {
    let cases = [
        ("unreachable", "host-unreachable"),
        ("authentication", "authentication-failed"),
        ("hostkey", "host-key-unverified"),
        ("opaque", "session-failed"),
        ("exit70", "unsupported-host"),
        ("exit9", "unexpected-exit"),
    ];
    assert_eq!(cases.len(), TRANSPORT_FAILURE_CASE_COUNT, "fixture case list changed size");
    let mut observed: HashSet<&str> = HashSet::new();
    let mut exercised = 0usize;
    for (mode, expected) in cases {
        let fixture = Fixture::new();
        fixture.mode(mode);
        let Err(error) = probe(&fixture).await else {
            panic!("{mode} produced a parsed result instead of a failure");
        };
        assert_eq!(label(&error), expected, "{mode} produced {error:?}");
        observed.insert(label(&error));
        exercised += 1;
    }
    assert_eq!(exercised, TRANSPORT_FAILURE_CASE_COUNT, "every failure case was exercised");
    assert_eq!(observed.len(), TRANSPORT_FAILURE_CASE_COUNT, "distinct typed failures");
}

#[test]
fn invalid_host_coordinates_are_refused_at_the_request_boundary() {
    let refusals: [(&str, &str, Option<&str>, u16); 3] = [
        ("host", "host with spaces", Some(USER), PORT),
        ("host", "", Some(USER), PORT),
        ("user", HOST, Some("bad user"), PORT),
    ];
    let mut exercised = 0usize;
    for (field, host, user, port) in refusals {
        let outcome = RemoteHostSpecsRequest::new(host.to_owned(), user.map(str::to_owned), port);
        let Err(error) = outcome else {
            panic!("{field}={host:?} was accepted");
        };
        let SshHostSpecsError::InvalidRequest { field: actual } = error else {
            panic!("{field}={host:?} produced {error:?}");
        };
        assert_eq!(actual, field, "{host:?}");
        exercised += 1;
    }
    assert_eq!(exercised, refusals.len(), "every coordinate refusal was exercised");
}

#[tokio::test]
async fn unsafe_trust_material_is_refused_before_a_process_is_created() {
    let fields = ["timeout", "ssh_binary"];
    let mut exercised = 0usize;
    for field in fields {
        let fixture = Fixture::new();
        let mut config = fixture.config();
        match field {
            "timeout" => config.timeout = Duration::ZERO,
            "ssh_binary" => config.ssh_binary = PathBuf::from(NOT_EXECUTABLE),
            other => panic!("unhandled trust field: {other}"),
        }
        let outcome = probe_host_specs(config, &request()).await;
        let Err(error) = outcome else {
            panic!("{field} was accepted");
        };
        let SshHostSpecsError::InvalidRequest { field: actual } = error else {
            panic!("{field} produced {error:?}");
        };
        assert_eq!(actual, field);
        assert!(!fixture.spawned(), "{field} created an ssh process");
        exercised += 1;
    }
    assert_eq!(exercised, fields.len(), "every trust field was exercised");
}
