#[allow(dead_code)]
mod clone_operation {
    include!("../src/clone_operation.rs");

    #[test]
    fn poisoned_registry_lock_is_returned_as_an_error() {
        let registry = CloneJobRegistry::new();
        let poison_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _state = registry.state.lock().unwrap();
            panic!("poison clone registry state");
        }));

        assert!(poison_result.is_err());
        assert!(matches!(
            registry.active_job_count(),
            Err(shared_errors::Error::RemoteTransport { reason })
                if reason == CLONE_REGISTRY_LOCK_POISONED
        ));
    }
}
