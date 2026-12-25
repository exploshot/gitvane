use super::*;

impl GuiBusStore {
    pub fn receipt_changes(&self) -> watch::Sender<u64> {
        self.store.bus_receipt_changes.clone()
    }

    pub fn profile_changes(&self) -> watch::Receiver<u64> {
        self.store.profile_changes()
    }

    pub fn profile_change_status(&self) -> watch::Receiver<Result<()>> {
        self.store.profile_changes.status()
    }

    pub fn activate_profile_changes(&self) {
        self.store.profile_changes.activate();
    }

    pub fn deactivate_profile_changes(&self) {
        self.store.profile_changes.deactivate();
    }

    pub fn ensure_profile_changes(&self) {
        self.store.profile_changes.ensure_running();
    }

    pub fn profile_changes_open(&self) -> Result<bool> {
        self.store.profile_changes.is_open()
    }

    pub async fn gui_receipt_states(&self, human_id: String) -> Result<Vec<StoredBusReceiptState>> {
        let durable = self.store.durable_handle();
        self.store.with_writer_state(move |_| bus::gui_receipt_states(&durable, &human_id)).await
    }

    pub async fn register_gui_human(&self) -> Result<String> {
        self.register_human(bus::GUI_PRINCIPAL_ID.to_owned()).await
    }

    pub async fn register_human(&self, human_id: String) -> Result<String> {
        let now_ms = self.clock.now_ms()?;
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::register_human(&durable, &human_id, now_ms).map(|()| human_id)
            })
            .await
    }

    pub async fn open_note_thread(&self, thread_id: String) -> Result<()> {
        let now_ms = self.clock.now_ms()?;
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| bus::open_note_thread(&durable, &thread_id, now_ms))
            .await
    }

    pub async fn review_bridge(
        &self,
        human_id: String,
        review_ref: String,
    ) -> Result<(String, String)> {
        let now_ms = self.clock.now_ms()?;
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::review_bridge(&durable, &human_id, &review_ref, now_ms)
            })
            .await
    }

    pub async fn mailbox_mode(&self, human_id: String) -> Result<String> {
        let durable = self.store.durable_handle();
        self.store.with_writer_state(move |_| bus::mailbox_mode(&durable, &human_id)).await
    }

    pub async fn run_mailboxes(
        &self,
        human_id: String,
        run_id: String,
    ) -> Result<Vec<StoredBusMailbox>> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| bus::run_mailboxes(&durable, &human_id, &run_id))
            .await
    }

    pub async fn run_mailbox_revisions(
        &self,
        run_id: String,
    ) -> Result<Vec<StoredBusMailboxRevision>> {
        let durable = self.store.durable_handle();
        self.store.with_writer_state(move |_| bus::run_mailbox_revisions(&durable, &run_id)).await
    }

    pub async fn ack_gui_delivery(
        &self,
        human_id: String,
        delivery_id: String,
        claim_generation: u64,
        now_ms: i64,
    ) -> Result<()> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::ack_gui_delivery(&durable, &human_id, &delivery_id, claim_generation, now_ms)
            })
            .await
    }

    pub async fn read_bus_delivery(
        &self,
        recipient_id: String,
        delivery_id: String,
    ) -> Result<(StoredBusDelivery, Option<String>)> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::read_bus_delivery(&durable, &recipient_id, &delivery_id)
            })
            .await
    }

    pub async fn sent_bus_message(
        &self,
        sender_id: String,
        message_id: String,
    ) -> Result<shared_types::agent_bus::BusMessage> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| bus::sent_bus_message(&durable, &sender_id, &message_id))
            .await
    }

    pub async fn bus_delivery_body_bytes(
        &self,
        recipient_id: String,
        delivery_id: String,
    ) -> Result<usize> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::bus_delivery_body_bytes(&durable, &recipient_id, &delivery_id)
            })
            .await
    }

    pub async fn bind_run_principal(
        &self,
        run_id: String,
        fence: u64,
    ) -> Result<StoredBusRunPrincipal> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| bus::bind_run_principal(&durable, &run_id, fence))
            .await
    }

    pub async fn run_bus_page(
        &self,
        run_id: String,
        owner_instance: String,
        fence: u64,
        after_seq: i64,
        limit: u32,
    ) -> Result<Vec<StoredBusPageRow>> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::run_bus_page(&durable, &run_id, &owner_instance, fence, after_seq, limit)
            })
            .await
    }

    pub async fn run_inbox_delivery_recipient(
        &self,
        run_id: String,
        owner_instance: String,
        fence: u64,
        delivery_id: String,
    ) -> Result<String> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::run_inbox_delivery_recipient(
                    &durable,
                    &run_id,
                    &owner_instance,
                    fence,
                    &delivery_id,
                )
            })
            .await
    }

    pub async fn current_session_run_id(&self, recipient_id: String) -> Result<Option<String>> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| bus::current_session_run_id(&durable, &recipient_id))
            .await
    }

    pub async fn close(&self) -> Result<()> {
        self.store.close().await
    }

    pub async fn insert_bus_outbox(&self, send: StoredBusSend) -> Result<StoredBusSendOutcome> {
        let durable = self.store.durable_handle();
        self.store.with_writer_state(move |_| bus::insert_bus_outbox(&durable, send)).await
    }

    pub async fn claim_bus_delivery(
        &self,
        claim: StoredBusClaim,
    ) -> Result<Option<StoredBusDelivery>> {
        let clock = Arc::clone(&self.clock);
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| bus::claim_bus_delivery(&durable, claim, clock.as_ref()))
            .await
    }

    pub async fn ack_bus_delivery(&self, ack: StoredBusAck) -> Result<()> {
        let clock = Arc::clone(&self.clock);
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| bus::ack_bus_delivery(&durable, ack, clock.as_ref()))
            .await
    }

    pub async fn release_bus_delivery(&self, release: StoredBusAck) -> Result<()> {
        let clock = Arc::clone(&self.clock);
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::release_bus_delivery(&durable, release, clock.as_ref())
            })
            .await
    }

    pub async fn send_validated<F>(
        &self,
        request: StoredBusSendRequest,
        decide: F,
    ) -> Result<StoredBusSendOutcome>
    where
        F: FnMut(StoredBusSendContext) -> Result<StoredBusSendDecision> + Send + 'static,
    {
        let durable = self.store.durable_handle();
        self.store.with_writer_state(move |_| bus::send_validated(&durable, &request, decide)).await
    }

    pub async fn send_review_validated<F>(
        &self,
        human_id: String,
        request: StoredBusSendRequest,
        run_ids: Vec<String>,
        decide: F,
    ) -> Result<(StoredBusSendOutcome, Option<(String, bool)>, bool)>
    where
        F: FnMut(StoredBusSendContext) -> Result<StoredBusSendDecision> + Send + 'static,
    {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::send_review_validated(&durable, &human_id, &request, &run_ids, decide)
            })
            .await
    }

    pub async fn bus_page(
        &self,
        recipient_id: String,
        after_seq: i64,
        limit: u32,
    ) -> Result<Vec<StoredBusPageRow>> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| bus::bus_page(&durable, &recipient_id, after_seq, limit))
            .await
    }

    pub async fn gui_conversation_page(
        &self,
        human_id: String,
        after_seq: i64,
        limit: u32,
    ) -> Result<Vec<StoredBusConversationRow>> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::gui_conversation_page(&durable, &human_id, after_seq, limit)
            })
            .await
    }

    pub async fn gui_recent_conversation_page(
        &self,
        human_id: String,
        limit: u32,
    ) -> Result<Vec<StoredBusConversationRow>> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::gui_recent_conversation_page(&durable, &human_id, limit)
            })
            .await
    }

    pub async fn gui_run_conversation_page(
        &self,
        human_id: String,
        thread_id: String,
        run_id: String,
        before_seq: Option<i64>,
        limit: u32,
    ) -> Result<Vec<StoredBusConversationRow>> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::gui_run_conversation_page(
                    &durable, &human_id, &thread_id, &run_id, before_seq, limit,
                )
            })
            .await
    }

    pub async fn pending_bus_delivery_sequences(&self, recipient_id: String) -> Result<Vec<i64>> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::pending_bus_delivery_sequences(&durable, &recipient_id)
            })
            .await
    }

    pub async fn held_bus_page(
        &self,
        human_id: String,
        recipient_id: String,
        after_seq: i64,
        limit: u32,
    ) -> Result<Vec<StoredBusPageRow>> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::held_bus_page(&durable, &human_id, &recipient_id, after_seq, limit)
            })
            .await
    }

    pub async fn held_run_bus_page(
        &self,
        human_id: String,
        run_id: String,
        recipient_id: String,
        after_seq: i64,
        limit: u32,
    ) -> Result<Vec<StoredBusPageRow>> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::held_run_bus_page(
                    &durable,
                    &human_id,
                    &run_id,
                    &recipient_id,
                    after_seq,
                    limit,
                )
            })
            .await
    }

    pub async fn release_held_bus_delivery(
        &self,
        human_id: String,
        delivery_id: String,
        recipient_id: Option<String>,
        run_id: Option<String>,
    ) -> Result<Option<String>> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::release_held_bus_delivery(
                    &durable,
                    &human_id,
                    &delivery_id,
                    recipient_id.as_deref(),
                    run_id.as_deref(),
                )
            })
            .await
    }

    pub async fn sweep_bus_retention(&self, cutoff_ms: i64) -> Result<StoredBusRetentionOutcome> {
        let durable = self.store.durable_handle();
        self.store.with_writer_state(move |_| bus::sweep_bus_retention(&durable, cutoff_ms)).await
    }

    pub async fn set_bus_mailbox_mode(
        &self,
        human_id: String,
        principal_id: String,
        mode: String,
        pending_cap: u32,
        changed_at_ms: i64,
    ) -> Result<()> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::set_bus_mailbox_mode(
                    &durable,
                    &human_id,
                    &principal_id,
                    &mode,
                    pending_cap,
                    changed_at_ms,
                )
            })
            .await
    }

    pub async fn set_run_mailbox_mode(
        &self,
        human_id: String,
        run_id: String,
        principal_id: String,
        mode: String,
        changed_at_ms: i64,
    ) -> Result<()> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::set_run_mailbox_mode(
                    &durable,
                    &human_id,
                    &run_id,
                    &principal_id,
                    &mode,
                    changed_at_ms,
                )
            })
            .await
    }

    pub async fn grant_bus_thread(
        &self,
        human_id: String,
        sender_id: String,
        recipient_id: String,
        thread_id: String,
        expires_at_ms: Option<i64>,
    ) -> Result<()> {
        let durable = self.store.durable_handle();
        self.store
            .with_writer_state(move |_| {
                bus::grant_bus_thread(
                    &durable,
                    &human_id,
                    &sender_id,
                    &recipient_id,
                    &thread_id,
                    expires_at_ms,
                )
            })
            .await
    }
}
