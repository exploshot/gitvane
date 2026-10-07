mod subject {
    include!("../src/model_providers.rs");

    const ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000000097";
    const ACCOUNT_TIMESTAMP: i64 = 1;
    const ACCOUNT_CAP: usize = 1;
    const LOOPBACK_ENDPOINT: &str = "http://127.0.0.1:1";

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
    fn mutation_revision_mismatch_is_a_typed_conflict() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let store = store::open_app_sql_store(directory.path()).expect("sql store");
        let (_, initial_revision) =
            store.load_configured_account_registry_revision().expect("initial registry");
        let profile = endpoint_profile();
        let account = profile.id.clone();
        let mutated_revision = store
            .mutate_configured_account_registry(
                initial_revision,
                AccountRegistryMutation::Add(profile),
            )
            .expect("add account");
        let later_revision = store
            .mutate_configured_account_registry(
                mutated_revision.clone(),
                AccountRegistryMutation::Remove(account),
            )
            .expect("remove account");

        assert!(matches!(
            verify_mutation_revision(&mutated_revision, &later_revision),
            Err(Error::AccountRegistry { reason: AccountRegistryRejection::RevisionConflict })
        ));
        verify_mutation_revision(&mutated_revision, &mutated_revision)
            .expect("matching mutation revision");
    }
}
