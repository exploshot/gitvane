use shared_errors::{AgentBusRejection, ERROR_CODES, Error, ErrorClass};

const BUS_REJECTION_COUNT: usize = 20;

#[test]
fn bus_rejections_have_distinct_codes_and_classes() {
    use AgentBusRejection as Reason;

    let cases = [
        (Reason::UnknownPrincipal, "agent_bus_unknown_principal", ErrorClass::NotFound),
        (Reason::UnknownThread, "agent_bus_unknown_thread", ErrorClass::NotFound),
        (Reason::GrantDenied, "agent_bus_grant_denied", ErrorClass::Refused),
        (Reason::MailboxRefused, "agent_bus_mailbox_refused", ErrorClass::Refused),
        (Reason::MailboxHeld, "agent_bus_mailbox_held", ErrorClass::Refused),
        (Reason::QueueFull, "agent_bus_queue_full", ErrorClass::Busy),
        (Reason::SubscriptionCapacity, "agent_bus_subscription_capacity", ErrorClass::Busy),
        (Reason::DuplicateKeyConflict, "agent_bus_duplicate_key_conflict", ErrorClass::Conflict),
        (Reason::BodyTooLarge, "agent_bus_body_too_large", ErrorClass::InvalidInput),
        (Reason::InvalidBody, "agent_bus_invalid_body", ErrorClass::InvalidInput),
        (Reason::InvalidReference, "agent_bus_invalid_reference", ErrorClass::InvalidInput),
        (Reason::RateLimited, "agent_bus_rate_limited", ErrorClass::Busy),
        (Reason::HopLimit, "agent_bus_hop_limit", ErrorClass::Refused),
        (Reason::LeaseLost, "agent_bus_lease_lost", ErrorClass::Conflict),
        (Reason::ClaimExpired, "agent_bus_claim_expired", ErrorClass::Conflict),
        (Reason::ClockRegression, "agent_bus_clock_regression", ErrorClass::Conflict),
        (Reason::CursorExpired, "agent_bus_cursor_expired", ErrorClass::Conflict),
        (Reason::StorageUnavailable, "agent_bus_storage_unavailable", ErrorClass::Internal),
        (Reason::NetworkMountRefused, "agent_bus_network_mount_refused", ErrorClass::Refused),
        (Reason::GuiOwnerBusy, "agent_bus_gui_owner_busy", ErrorClass::Busy),
    ];
    let mapped = ERROR_CODES.iter().filter(|code| code.starts_with("agent_bus_")).count();
    assert!(!cases.is_empty());
    assert!(mapped > 0);
    assert_eq!(cases.len(), mapped);
    let mut codes = std::collections::HashSet::new();
    for (reason, code, class) in cases {
        let error = Error::AgentBus { reason };
        assert_eq!(error.code(), code);
        assert_eq!(error.class(), class);
        assert!(codes.insert(code));
    }
    assert_eq!(codes.len(), BUS_REJECTION_COUNT);
}
