use shared_types::microvm::host_guest_architecture;

#[test]
fn host_guest_architecture_matches_compile_target() {
    #[cfg(target_arch = "aarch64")]
    assert_eq!(
        host_guest_architecture(),
        Some(shared_types::microvm::GuestArchitecture::Aarch64)
    );
    #[cfg(target_arch = "x86_64")]
    assert_eq!(
        host_guest_architecture(),
        Some(shared_types::microvm::GuestArchitecture::X86_64)
    );
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    assert_eq!(host_guest_architecture(), None);
}
