mod subject {
    include!("../src/model_providers.rs");

    const ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000000097";
    const ACCOUNT_TIMESTAMP: i64 = 1;
    const ACCOUNT_CAP: usize = 1;
    const INCREASED_CAP: usize = 2;
    const LOOPBACK_ENDPOINT: &str = "http://127.0.0.1:1";
    const CODEX_CREDENTIAL_FILE: &str = "auth.json";
    const VALID_CREDENTIAL_BYTES: &[u8] = br#"{"session":"present"}"#;

    fn endpoint_profile() -> AccountProfile {
        AccountProfile {
            id: shared_types::account_registry::AccountId::try_from(ACCOUNT_ID.to_owned())
                .expect("account ID"),
            tool: AccountToolKind::Codex,
            label: "Local Codex".to_owned(),
            credential: AccountCredentialReference::Endpoint { url: LOOPBACK_ENDPOINT.to_owned() },
            enabled: true,
            concurrency_cap: ACCOUNT_CAP,
            created_at_unix_seconds: ACCOUNT_TIMESTAMP,
            updated_at_unix_seconds: ACCOUNT_TIMESTAMP,
        }
    }

    #[tokio::test]
    async fn prepared_probe_keeps_account_and_endpoint_from_one_revision_after_removal() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let store = Arc::new(store::open_app_sql_store(directory.path()).expect("sql store"));
        let profiles = directory.path().join("profiles");
        let initial = snapshot(Arc::clone(&store), &profiles).expect("initial snapshot");
        let profile = endpoint_profile();
        let account = profile.id.clone();
        let added = mutate(
            Arc::clone(&store),
            &profiles,
            initial.revision,
            AccountRegistryMutation::Add(profile),
        )
        .expect("add account");
        let prepared = prepare_snapshot(Arc::clone(&store), &profiles).expect("prepared snapshot");
        assert_eq!(prepared.snapshot.revision, added.revision);
        assert_eq!(prepared.probes.len(), 1);
        assert_eq!(prepared.probes[0].1, LOOPBACK_ENDPOINT);
        store
            .mutate_configured_account_registry(
                added.revision.clone(),
                AccountRegistryMutation::Remove(account),
            )
            .expect("remove account between preparation and probe");

        let probed = probe_availability(prepared).await.expect("probe prepared snapshot");
        assert_eq!(probed.revision, added.revision);
        assert_eq!(probed.accounts.len(), 1);
        assert_eq!(probed.accounts[0].id, ACCOUNT_ID);
        assert!(matches!(probed.accounts[0].availability, ModelProviderAvailability::Unreachable));
    }

    #[test]
    fn committed_mutation_reports_its_own_revision_after_peer_removal() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let store = Arc::new(store::open_app_sql_store(directory.path()).expect("sql store"));
        let profiles = directory.path().join("profiles");
        let (_, initial_revision) =
            store.load_configured_account_registry_revision().expect("initial registry");
        let profile = endpoint_profile();
        let account = profile.id.clone();
        let (applied_registry, applied_revision) = store
            .mutate_configured_account_registry(
                initial_revision,
                AccountRegistryMutation::Add(profile),
            )
            .expect("add account");
        let (_, later_revision) = store
            .mutate_configured_account_registry(
                applied_revision.clone(),
                AccountRegistryMutation::Remove(account),
            )
            .expect("remove account");
        assert_ne!(applied_revision, later_revision);
        let prepared = prepare_applied_mutation(
            Arc::clone(&store),
            &profiles,
            &applied_registry,
            applied_revision.clone(),
        )
        .expect("committed mutation snapshot");
        assert_eq!(prepared.snapshot.revision, applied_revision);
        assert_eq!(prepared.snapshot.accounts.len(), 1);
        assert_eq!(prepared.snapshot.accounts[0].id, ACCOUNT_ID);
        assert_eq!(prepared.snapshot.accounts[0].concurrency_cap, ACCOUNT_CAP);
        assert!(store.load_model_account_pool_state().expect("pool state").is_none());
    }

    #[test]
    fn stale_reconciliation_preserves_newer_account_capacity() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let store = Arc::new(store::open_app_sql_store(directory.path()).expect("sql store"));
        let (_, initial_revision) =
            store.load_configured_account_registry_revision().expect("initial registry");
        let profile = endpoint_profile();
        let account = profile.id.clone();
        let (stale_registry, stale_revision) = store
            .mutate_configured_account_registry(
                initial_revision,
                AccountRegistryMutation::Add(profile),
            )
            .expect("add account");
        assert!(
            reconcile_pool(Arc::clone(&store), &stale_registry, stale_revision.clone())
                .expect("initial reconciliation")
        );

        let (latest_registry, latest_revision) = store
            .mutate_configured_account_registry(
                stale_revision.clone(),
                AccountRegistryMutation::SetConcurrency { account, concurrency_cap: INCREASED_CAP },
            )
            .expect("increase capacity");
        assert!(
            reconcile_pool(Arc::clone(&store), &latest_registry, latest_revision)
                .expect("latest reconciliation")
        );
        let latest_pool = store.load_model_account_pool_state().expect("latest pool");

        assert!(
            !reconcile_pool(Arc::clone(&store), &stale_registry, stale_revision)
                .expect("stale reconciliation")
        );
        assert_eq!(store.load_model_account_pool_state().expect("preserved pool"), latest_pool);
        let statuses = AccountPool::load_existing(store, Arc::new(SystemAccountPoolClock))
            .expect("durable pool")
            .expect("configured pool")
            .snapshot()
            .expect("pool snapshot");
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].concurrency_cap, INCREASED_CAP);
    }

    #[test]
    fn snapshot_retries_when_registry_changes_before_pool_read() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let store = Arc::new(store::open_app_sql_store(directory.path()).expect("sql store"));
        let profiles = directory.path().join("profiles");
        let initial = snapshot(Arc::clone(&store), &profiles).expect("initial snapshot");
        let profile = endpoint_profile();
        let account = profile.id.clone();
        let added = mutate(
            Arc::clone(&store),
            &profiles,
            initial.revision,
            AccountRegistryMutation::Add(profile),
        )
        .expect("add account");
        let (old_registry, old_revision) =
            store.load_configured_account_registry_revision().expect("old registry");
        assert_eq!(old_revision, added.revision);
        let (_, new_revision) = store
            .mutate_configured_account_registry(
                old_revision.clone(),
                AccountRegistryMutation::Remove(account),
            )
            .expect("remove account between reads");
        assert!(store.load_model_account_pool_state().expect("pool state").is_none());
        let stale = prepare_snapshot_at_revision(
            Arc::clone(&store),
            &profiles,
            &old_registry,
            old_revision,
        )
        .expect("retryable snapshot");
        assert!(stale.is_none());
        let fresh = snapshot(store, &profiles).expect("current snapshot");
        assert_eq!(fresh.revision, new_revision);
        assert!(fresh.accounts.is_empty());
    }

    #[test]
    fn snapshot_retries_before_exposing_new_capacity_with_old_revision() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let store = Arc::new(store::open_app_sql_store(directory.path()).expect("sql store"));
        let profiles = directory.path().join("profiles");
        let initial = snapshot(Arc::clone(&store), &profiles).expect("initial snapshot");
        let profile = endpoint_profile();
        let account = profile.id.clone();
        let added = mutate(
            Arc::clone(&store),
            &profiles,
            initial.revision,
            AccountRegistryMutation::Add(profile),
        )
        .expect("add account");
        let (old_registry, old_revision) =
            store.load_configured_account_registry_revision().expect("old registry");
        assert_eq!(old_revision, added.revision);
        let increased = mutate(
            Arc::clone(&store),
            &profiles,
            old_revision.clone(),
            AccountRegistryMutation::SetConcurrency { account, concurrency_cap: INCREASED_CAP },
        )
        .expect("increase capacity between reads");
        let stale = prepare_snapshot_at_revision(
            Arc::clone(&store),
            &profiles,
            &old_registry,
            old_revision,
        )
        .expect("retryable snapshot");
        assert!(stale.is_none());
        let fresh = snapshot(store, &profiles).expect("current snapshot");
        assert_eq!(fresh.revision, increased.revision);
        assert_eq!(fresh.accounts[0].concurrency_cap, INCREASED_CAP);
    }

    #[test]
    fn snapshot_marks_capacity_unavailable_until_pool_matches_committed_registry() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let store = Arc::new(store::open_app_sql_store(directory.path()).expect("sql store"));
        let profiles = directory.path().canonicalize().expect("canonical root").join("profiles");
        let initial = snapshot(Arc::clone(&store), &profiles).expect("initial snapshot");
        let mut profile = endpoint_profile();
        profile.credential = AccountCredentialReference::SubscriptionProfile;
        let profile_directory = profiles.join(profile.directory_name());
        std::fs::create_dir_all(&profile_directory).expect("profile directory");
        std::fs::write(profile_directory.join(CODEX_CREDENTIAL_FILE), VALID_CREDENTIAL_BYTES)
            .expect("credential");
        let account = profile.id.clone();
        let added = mutate(
            Arc::clone(&store),
            &profiles,
            initial.revision,
            AccountRegistryMutation::Add(profile),
        )
        .expect("add account");
        let (registry, revision) = store
            .mutate_configured_account_registry(
                added.revision,
                AccountRegistryMutation::SetConcurrency { account, concurrency_cap: INCREASED_CAP },
            )
            .expect("increase capacity before reconciliation");
        let pending = snapshot(Arc::clone(&store), &profiles).expect("pending snapshot");
        assert_eq!(pending.revision, revision);
        assert_eq!(pending.accounts.len(), 1);
        assert_eq!(pending.accounts[0].concurrency_cap, INCREASED_CAP);
        assert!(matches!(pending.accounts[0].availability, ModelProviderAvailability::Unavailable));
        assert_eq!(pending.available_capacity, 0);
        assert_eq!(pending.cooling_capacity, 0);

        assert!(reconcile_pool(Arc::clone(&store), &registry, revision).expect("reconcile"));
        let ready = snapshot(store, &profiles).expect("reconciled snapshot");
        assert_eq!(ready.accounts[0].concurrency_cap, INCREASED_CAP);
        assert!(matches!(ready.accounts[0].availability, ModelProviderAvailability::SignedIn));
        assert_eq!(ready.available_capacity, INCREASED_CAP);
    }
}
