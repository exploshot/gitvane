use super::*;

impl SqlStore {
    pub async fn write_stack(&self, record: StackRecord) -> Result<()> {
        self.write_engine(payload_bytes_of(&record)?, move |engine| {
            StackGroup::new(engine).write_stack(&record)
        })
        .await
    }

    pub async fn write_stack_at_revision(
        &self,
        record: StackRecord,
        import: Option<StackImportRecord>,
        expected_revision: i64,
    ) -> Result<()> {
        self.write_engine(payload_bytes_of(&(&record, &import))?, move |engine| {
            StackGroup::new(engine).write_stack_at_revision(
                &record,
                import.as_ref(),
                expected_revision,
            )
        })
        .await
    }

    pub async fn record_submission_binding(
        &self,
        operation_id: RecordId,
        repository_identity: String,
        branch_name: String,
        binding: crate::sql::stack_records::StackProviderBindingDetails,
        updated_at: i64,
    ) -> Result<()> {
        self.write_engine(payload_bytes_of(&(&branch_name, &binding))?, move |engine| {
            StackGroup::new(engine).record_submission_binding(
                &operation_id,
                &repository_identity,
                &branch_name,
                &binding,
                updated_at,
            )
        })
        .await
    }

    pub async fn create_stack(
        &self,
        record: StackRecord,
        import: Option<StackImportRecord>,
    ) -> Result<bool> {
        self.write_engine(payload_bytes_of(&(&record, &import))?, move |engine| {
            StackGroup::new(engine).create_stack(&record, import.as_ref())
        })
        .await
    }

    pub async fn import_stack(
        &self,
        stack_record: StackRecord,
        import: StackImportRecord,
    ) -> Result<()> {
        self.write_engine(payload_bytes_of(&(&stack_record, &import))?, move |engine| {
            StackGroup::new(engine).import_stack(&stack_record, &import)
        })
        .await
    }

    pub async fn replace_stack_if_unchanged(
        &self,
        expected: StackWithImport,
        replacement: StackRecord,
    ) -> Result<()> {
        self.write_engine(payload_bytes_of(&(&expected, &replacement))?, move |engine| {
            StackGroup::new(engine).replace_stack_if_unchanged(&expected, &replacement)
        })
        .await
    }

    pub async fn rename_stack(
        &self,
        stack_id: String,
        repository_identity: String,
        expected_display_name: Option<String>,
        display_name: String,
        updated_at: i64,
    ) -> Result<StackWithImport> {
        self.write_engine(
            payload_bytes_of(&(&expected_display_name, &display_name))?,
            move |engine| {
                StackGroup::new(engine).rename_stack(
                    &stack_id,
                    &repository_identity,
                    expected_display_name.as_deref(),
                    &display_name,
                    updated_at,
                )
            },
        )
        .await
    }

    pub async fn apply_stack_import(&self, application: StackImportApplication) -> Result<()> {
        self.write_engine(payload_bytes_of(&application)?, move |engine| {
            StackGroup::new(engine).apply_stack_import(&application)
        })
        .await
    }

    pub async fn load_stack(
        &self,
        id: String,
        repository_identity: String,
    ) -> Result<Option<StackRecord>> {
        self.read_engine(move |engine| {
            StackGroup::new(engine).load_stack(&id, &repository_identity)
        })
        .await
    }

    pub async fn load_stack_with_import(
        &self,
        id: String,
        repository_identity: String,
    ) -> Result<Option<StackWithImport>> {
        self.read_engine(move |engine| {
            StackGroup::new(engine).load_stack_with_import(&id, &repository_identity)
        })
        .await
    }

    pub async fn list_stacks_for_repository(
        &self,
        repository_identity: String,
    ) -> Result<Vec<StackRecord>> {
        self.read_engine(move |engine| {
            StackGroup::new(engine).list_stacks_for_repository(&repository_identity)
        })
        .await
    }

    pub async fn stack_revision(&self, repository_identity: String) -> Result<i64> {
        self.read_engine(move |engine| StackGroup::new(engine).stack_revision(&repository_identity))
            .await
    }

    pub async fn delete_stack(&self, id: String, repository_identity: String) -> Result<bool> {
        self.write_engine(payload_bytes_of(&(&id, &repository_identity))?, move |engine| {
            StackGroup::new(engine).delete_stack(&id, &repository_identity)
        })
        .await
    }

    pub async fn begin_stack_operation(&self, record: StackOperationRecord) -> Result<()> {
        self.write_engine(payload_bytes_of(&record)?, move |engine| {
            StackGroup::new(engine).begin_stack_operation(&record)
        })
        .await
    }

    pub async fn complete_stack_restack(
        &self,
        completion: StackRestackCompletion,
    ) -> Result<StackOperationRecord> {
        self.write_engine(payload_bytes_of(&completion)?, move |engine| {
            StackGroup::new(engine).complete_stack_restack(&completion)
        })
        .await
    }

    pub async fn load_stack_operation_restore_edges(
        &self,
        operation_id: RecordId,
        repository_identity: String,
    ) -> Result<Vec<StackEdgeRecord>> {
        self.read_engine(move |engine| {
            StackGroup::new(engine)
                .stack_operation_restore_edges(&operation_id, &repository_identity)
        })
        .await
    }

    pub async fn transition_stack_operation_state(
        &self,
        id: RecordId,
        repository_identity: String,
        next_state: StackOperationStateRecord,
        updated_at_unix_ms: i64,
    ) -> Result<StackOperationRecord> {
        self.write_engine(payload_bytes_of(&(&repository_identity, &next_state))?, move |engine| {
            StackGroup::new(engine).transition_stack_operation_state(
                &id,
                &repository_identity,
                &next_state,
                updated_at_unix_ms,
            )
        })
        .await
    }

    pub async fn set_stack_operation_step_state(
        &self,
        operation_id: RecordId,
        repository_identity: String,
        ordinal: i32,
        state: StoredStackStepState,
        updated_at_unix_ms: i64,
    ) -> Result<()> {
        self.write_engine(
            payload_bytes_of(&(
                &operation_id,
                &ordinal,
                &repository_identity,
                &state,
                &updated_at_unix_ms,
            ))?,
            move |engine| {
                StackGroup::new(engine).set_stack_operation_step_state(
                    &operation_id,
                    &repository_identity,
                    ordinal,
                    state,
                    updated_at_unix_ms,
                )
            },
        )
        .await
    }

    pub async fn resolve_uncertain_submission_step(
        &self,
        operation_id: RecordId,
        repository_identity: String,
        ordinal: i32,
        state: StoredStackStepState,
        updated_at_unix_ms: i64,
    ) -> Result<StackOperationRecord> {
        self.write_engine(
            payload_bytes_of(&(
                &operation_id,
                &ordinal,
                &repository_identity,
                &state,
                &updated_at_unix_ms,
            ))?,
            move |engine| {
                StackGroup::new(engine).resolve_uncertain_submission_step(
                    &operation_id,
                    &repository_identity,
                    ordinal,
                    state,
                    updated_at_unix_ms,
                )
            },
        )
        .await
    }

    pub async fn append_stack_operation_steps(
        &self,
        operation_id: RecordId,
        repository_identity: String,
        steps: Vec<StackOperationStepRecord>,
        updated_at_unix_ms: i64,
    ) -> Result<()> {
        self.write_engine(payload_bytes_of(&steps)?, move |engine| {
            StackGroup::new(engine).append_stack_operation_steps(
                &operation_id,
                &repository_identity,
                &steps,
                updated_at_unix_ms,
            )
        })
        .await
    }

    pub async fn find_stack_operation(
        &self,
        id: RecordId,
        repository_identity: String,
    ) -> Result<Option<StackOperationRecord>> {
        self.read_engine(move |engine| {
            StackGroup::new(engine).find_stack_operation(&id, &repository_identity)
        })
        .await
    }

    pub async fn list_incomplete_stack_operations(
        &self,
        repository_identity: String,
    ) -> Result<Vec<StackOperationRecord>> {
        self.read_engine(move |engine| {
            StackGroup::new(engine).list_incomplete_stack_operations(&repository_identity)
        })
        .await
    }

    pub async fn stack_operation_in_flight(
        &self,
        repository_identity: String,
        stack_id: String,
    ) -> Result<Option<String>> {
        self.read_engine(move |engine| {
            StackGroup::new(engine).stack_operation_in_flight(&stack_id, &repository_identity)
        })
        .await
    }

    pub async fn list_recoverable_stack_operations(
        &self,
        repository_identity: String,
    ) -> Result<Vec<StackOperationRecord>> {
        self.read_engine(move |engine| {
            StackGroup::new(engine).list_recoverable_stack_operations(&repository_identity)
        })
        .await
    }

    pub async fn list_stack_operation_ids_for_stack(
        &self,
        stack_id: String,
        repository_identity: String,
    ) -> Result<Vec<RecordId>> {
        self.read_engine(move |engine| {
            StackGroup::new(engine)
                .list_stack_operation_ids_for_stack(&stack_id, &repository_identity)
        })
        .await
    }

    pub async fn prune_stack_operation_retention(
        &self,
        repository_identity: String,
    ) -> Result<usize> {
        self.maintenance_engine(payload_bytes_of(&repository_identity)?, move |engine| {
            StackGroup::new(engine).prune_stack_operation_retention(&repository_identity)
        })
        .await
    }
}
