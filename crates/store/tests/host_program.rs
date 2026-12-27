use shared_errors::HostProgramKind;
use shared_types::host_program::{HostProgramPin, ProgramChecksum};
use store::host_program::{ProgramDownload, host_program, verified_host_program};

const PROGRAM: &[u8] = b"hello";

fn pin() -> HostProgramPin {
    HostProgramPin {
        kind: HostProgramKind::ClaudeCode,
        version: "1",
        url: "",
        checksum: ProgramChecksum::Sha256(
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
        ),
        download_bytes: PROGRAM.len() as u64,
        archive_entry: None,
    }
}

#[test]
fn a_damaged_program_of_the_right_length_is_removed_to_be_downloaded_again() {
    let data = tempfile::tempdir().expect("data");
    let mut download = ProgramDownload::begin(data.path(), pin()).expect("begin");
    download.write(PROGRAM).expect("write");
    download.install().expect("install");
    let installed = verified_host_program(data.path(), &pin()).expect("verify").expect("present");
    let mut permissions = std::fs::metadata(&installed.path).expect("metadata").permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o600);
    std::fs::set_permissions(&installed.path, permissions).expect("writable");
    let damaged = vec![b'x'; usize::try_from(installed.bytes).expect("length")];
    std::fs::write(&installed.path, damaged).expect("damage");

    assert!(verified_host_program(data.path(), &pin()).expect("verify").is_none());
    assert!(host_program(data.path(), &pin()).expect("lookup").is_none());
}
