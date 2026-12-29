use shared_errors::HostProgramKind;

use crate::microvm::GuestArchitecture;

const ANTIGRAVITY_VERSION: &str = "1.6.2";
pub const CLAUDE_CODE_PROGRAM_VERSION: &str = "2.1.352";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramChecksum {
    Sha256(&'static str),
    Sha512(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostProgramPin {
    pub kind: HostProgramKind,
    pub version: &'static str,
    pub url: &'static str,
    pub checksum: ProgramChecksum,
    pub download_bytes: u64,
    pub archive_entry: Option<&'static str>,
}

pub fn antigravity_pin(architecture: GuestArchitecture) -> HostProgramPin {
    let (url, sha512, download_bytes) = match architecture {
        GuestArchitecture::X86_64 => (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.6.2-5702762789470208/linux-x64/cli_linux_x64.tar.gz",
            "97ce6d696c04f8cc871a92097c043e0f9d092298963a7ec2af8d9b5f72d83dc2b62ebb067fbf2ab8d4d06bbabb91408504dbfd24f93f557fd39d40088cdae971",
            132_330_982,
        ),
        GuestArchitecture::Aarch64 => (
            "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.6.2-5702762789470208/linux-arm/cli_linux_arm64.tar.gz",
            "5c5bdf9015fb5df32726e4e79d87ff19739288135281958f8c79291e2b14421283a454c3933600cc11dc0e4bc905bc62103d09df5b53046604afea968a35d05d",
            121_331_161,
        ),
    };
    HostProgramPin {
        kind: HostProgramKind::Antigravity,
        version: ANTIGRAVITY_VERSION,
        url,
        checksum: ProgramChecksum::Sha512(sha512),
        download_bytes,
        archive_entry: Some("antigravity"),
    }
}

pub fn claude_code_pin(architecture: GuestArchitecture) -> HostProgramPin {
    let (url, sha256, download_bytes) = match architecture {
        GuestArchitecture::X86_64 => (
            "https://downloads.claude.ai/claude-code-releases/2.1.352/linux-x64/claude",
            "8bc94a846d365351c589c3e249b3c15de0f4fa7b17e32b903ad137d9cfdfa2fa",
            319_918_768,
        ),
        GuestArchitecture::Aarch64 => (
            "https://downloads.claude.ai/claude-code-releases/2.1.352/linux-arm64/claude",
            "c8cb45c2b0d99c8ff8c8d5c82bee3164a367da500de74635afb656278edf8588",
            343_139_912,
        ),
    };
    HostProgramPin {
        kind: HostProgramKind::ClaudeCode,
        version: CLAUDE_CODE_PROGRAM_VERSION,
        url,
        checksum: ProgramChecksum::Sha256(sha256),
        download_bytes,
        archive_entry: None,
    }
}
