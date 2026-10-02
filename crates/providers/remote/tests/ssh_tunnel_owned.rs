#![cfg(target_os = "linux")]

use providers_remote::{SshTunnel, SshTunnelConfig};
use shared_errors::{RemoteConnectError, SshTunnelError};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(10);
const HELPER_LIMIT_SECONDS: u64 = 30;
const SSH_FAILURE_EXIT: i32 = 255;
const SSH_SHIM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ssh-shim.sh");

struct StderrHolder {
    root: tempfile::TempDir,
    child: tokio::process::Child,
}

async fn exists(path: &Path) {
    tokio::time::timeout(WAIT, async {
        while !path.exists() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap();
}

impl StderrHolder {
    async fn start() -> Self {
        let root = tempfile::tempdir().unwrap();
        let script = root.path().join("holder.py");
        fs::write(
            &script,
            r#"import array,os,select,socket,sys
root=sys.argv[1]; limit=int(sys.argv[2])
s=socket.socket(socket.AF_UNIX); s.bind(root+'/control.sock'); s.listen(1); s.settimeout(limit)
c,_=s.accept(); c.settimeout(limit)
message,ancillary,_,_=c.recvmsg(1,socket.CMSG_SPACE(array.array('i').itemsize))
assert message==b'F' and len(ancillary)==1
level,kind,data=ancillary[0]; assert level==socket.SOL_SOCKET and kind==socket.SCM_RIGHTS
fds=array.array('i'); fds.frombytes(data); assert len(fds)==1
with open(root+'/retained','wb') as output: output.write(b'retained')
c.sendall(b'R'); c.close(); s.close()
try:
    ready,_,_=select.select([sys.stdin.buffer],[],[],limit)
    assert ready and sys.stdin.buffer.read(1)==b''
finally:
    os.close(fds[0])
with open(root+'/released','wb') as output: output.write(b'released')
"#,
        )
        .unwrap();
        let child = tokio::process::Command::new("python3")
            .arg(&script)
            .arg(root.path())
            .arg(HELPER_LIMIT_SECONDS.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let holder = Self { root, child };
        exists(&holder.root.path().join("control.sock")).await;
        holder
    }

    async fn finish(mut self) {
        drop(self.child.stdin.take());
        let status = tokio::time::timeout(WAIT, self.child.wait()).await.unwrap().unwrap();
        assert!(status.success());
        assert_eq!(fs::read(self.root.path().join("released")).unwrap(), b"released");
    }
}

#[tokio::test]
async fn owned_open_reports_changed_host_key_without_retrying_ssh() {
    let root = tempfile::tempdir().unwrap();
    let hosts = root.path().join("known_hosts");
    fs::write(&hosts, b"populated fixture trust\n").unwrap();
    fs::write(root.path().join("shim-host-key-changed"), b"").unwrap();
    let binary = root.path().join("ssh-shim.sh");
    std::os::unix::fs::symlink(SSH_SHIM, &binary).unwrap();
    let error = match SshTunnel::open_owned(SshTunnelConfig {
        ssh_binary: binary,
        known_hosts: hosts,
        host: "fixture.example.test".into(),
        user: None,
        port: 22,
        pinned_host: None,
        pinned_proxy_command: None,
        pinned_proxy_jump: None,
        remote_socket: "/run/fixture.sock".into(),
        startup_timeout: WAIT,
    })
    .await
    {
        Ok(_) => panic!("changed host key must block tunnel startup"),
        Err(error) => error,
    };
    let public = shared_types::remote_connect::RemoteConnectFailure::from_error(&error);
    assert_eq!(
        public.code(),
        shared_types::remote_connect::RemoteConnectFailureCode::HostKeyChanged
    );
    assert_eq!(fs::read_to_string(root.path().join("calls")).unwrap().lines().count(), 1);
}

#[tokio::test]
async fn owned_open_preserves_host_key_failure_when_stderr_cleanup_times_out() {
    let mut holder = StderrHolder::start().await;
    let root = tempfile::tempdir().unwrap();
    let hosts = root.path().join("known_hosts");
    fs::write(&hosts, b"populated fixture trust\n").unwrap();
    let helper = root.path().join("ssh.py");
    let control =
        serde_json::to_string(holder.root.path().join("control.sock").to_str().unwrap()).unwrap();
    fs::write(
        &helper,
        format!(
            r#"import array,socket,sys
h=socket.socket(socket.AF_UNIX); h.settimeout({HELPER_LIMIT_SECONDS}); h.connect({control})
h.sendmsg([b'F'],[(socket.SOL_SOCKET,socket.SCM_RIGHTS,array.array('i',[2]))])
assert h.recv(1)==b'R'; h.close()
sys.stderr.write('@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\n')
sys.stderr.flush()
sys.exit({SSH_FAILURE_EXIT})
"#
        ),
    )
    .unwrap();
    fs::write(root.path().join("shim-python"), helper.to_str().unwrap()).unwrap();
    let binary = root.path().join("ssh-shim.sh");
    std::os::unix::fs::symlink(SSH_SHIM, &binary).unwrap();
    let result = tokio::time::timeout(
        WAIT,
        SshTunnel::open_owned(SshTunnelConfig {
            ssh_binary: binary,
            known_hosts: hosts,
            host: "fixture.example.test".into(),
            user: None,
            port: 22,
            pinned_host: None,
            pinned_proxy_command: None,
            pinned_proxy_jump: None,
            remote_socket: "/run/fixture.sock".into(),
            startup_timeout: WAIT,
        }),
    )
    .await;
    let retained = fs::read(holder.root.path().join("retained"));
    let holder_still_running = holder.child.try_wait().unwrap().is_none();
    holder.finish().await;
    assert_eq!(retained.unwrap(), b"retained");
    assert!(holder_still_running);
    let error = match result.unwrap() {
        Ok(_) => panic!("changed host key must block tunnel startup"),
        Err(error) => error,
    };
    let public = shared_types::remote_connect::RemoteConnectFailure::from_error(&error);
    assert_eq!(
        public.code(),
        shared_types::remote_connect::RemoteConnectFailureCode::HostKeyChanged
    );
    assert_eq!(
        public.cleanup_code(),
        Some(shared_types::remote_connect::RemoteConnectFailureCode::TunnelFailed)
    );
}

#[tokio::test]
async fn owned_open_retains_forwarding_refusal_and_actual_stderr_cleanup_timeout() {
    let mut holder = StderrHolder::start().await;
    let root = tempfile::tempdir().unwrap();
    let hosts = root.path().join("known_hosts");
    fs::write(&hosts, b"populated fixture trust\n").unwrap();
    let helper = root.path().join("ssh.py");
    let control =
        serde_json::to_string(holder.root.path().join("control.sock").to_str().unwrap()).unwrap();
    let observed = serde_json::to_string(root.path().join("local-path").to_str().unwrap()).unwrap();
    fs::write(
        &helper,
        format!(
            r#"import array,socket,sys,time
h=socket.socket(socket.AF_UNIX); h.settimeout({HELPER_LIMIT_SECONDS}); h.connect({control})
h.sendmsg([b'F'],[(socket.SOL_SOCKET,socket.SCM_RIGHTS,array.array('i',[2]))])
assert h.recv(1)==b'R'; h.close()
a=sys.argv[1:]; p=a[a.index('-L')+1].split(':')[0]
with open({observed},'w') as output: output.write(p)
with open(p,'wb') as output: output.write(b'not a forwarding socket')
time.sleep({HELPER_LIMIT_SECONDS})
"#
        ),
    )
    .unwrap();
    fs::write(root.path().join("shim-python"), helper.to_str().unwrap()).unwrap();
    let binary = root.path().join("ssh-shim.sh");
    std::os::unix::fs::symlink(SSH_SHIM, &binary).unwrap();
    let result = tokio::time::timeout(
        WAIT,
        SshTunnel::open_owned(SshTunnelConfig {
            ssh_binary: binary,
            known_hosts: hosts,
            host: "fixture.example.test".into(),
            user: None,
            port: 22,
            pinned_host: None,
            pinned_proxy_command: None,
            pinned_proxy_jump: None,
            remote_socket: "/run/fixture.sock".into(),
            startup_timeout: WAIT,
        }),
    )
    .await;
    let retained = fs::read(holder.root.path().join("retained"));
    let holder_still_running = holder.child.try_wait().unwrap().is_none();
    holder.finish().await;
    assert_eq!(retained.unwrap(), b"retained");
    assert!(holder_still_running);
    let error = match result.unwrap() {
        Ok(_) => panic!("non-socket forwarding path must fail"),
        Err(error) => error,
    };
    let public = shared_types::remote_connect::RemoteConnectFailure::from_error(&error);
    assert_eq!(public.code(), shared_types::remote_connect::RemoteConnectFailureCode::TunnelFailed);
    assert_eq!(
        public.cleanup_code(),
        Some(shared_types::remote_connect::RemoteConnectFailureCode::TunnelFailed)
    );
    let RemoteConnectError::CleanupFailed { primary, cleanup } = error else {
        panic!("both startup and cleanup errors must survive");
    };
    assert!(matches!(
        *primary,
        RemoteConnectError::Tunnel(SshTunnelError::InvalidConfig { field: "forwarding_socket" })
    ));
    assert!(matches!(*cleanup, RemoteConnectError::Tunnel(SshTunnelError::CleanupTimeout)));
    let local = PathBuf::from(fs::read_to_string(root.path().join("local-path")).unwrap());
    let directory = local.parent().unwrap();
    tokio::time::timeout(WAIT, async {
        while directory.exists() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap();
    assert!(!directory.exists());
}
