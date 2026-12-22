use super::*;

pub(super) fn verify_profile_ack(
    frame: &GuestFrame,
    id: &MicroVmSessionId,
    nonce: &[u8; HOST_NONCE_BYTES],
    prefix: &[u8],
    cli: &str,
    request_sequence: u64,
) -> Result<()> {
    if frame.channel() != GuestChannel::Control
        || frame.session_id() != id
        || frame.nonce() != nonce
        || frame.payload().len() != prefix.len() + cli.len()
        || !frame.payload().starts_with(prefix)
        || &frame.payload()[prefix.len()..] != cli.as_bytes()
        || frame.sequence() != request_sequence + OUTPUT_SEQUENCE_STEP
    {
        return Err(refused(MicroVmStage::Handshake, MicroVmRefusal::InvalidGuestProtocol));
    }
    Ok(())
}

pub(super) async fn revoke_profile(
    services: &SessionServices,
    id: &MicroVmSessionId,
    nonce: [u8; HOST_NONCE_BYTES],
    cli: &str,
    sequence: u64,
) -> Result<()> {
    let frame = GuestFrame::new(
        GuestChannel::Control,
        id.clone(),
        nonce,
        sequence,
        profile_control_payload(CONTROL_PROFILE_REVOKE, cli),
        FrameLimits::default(),
    )?;
    let transport = Arc::clone(&services.transport);
    let expected_id = id.clone();
    let reply = tokio::time::timeout(
        PROFILE_REVOKE_TIMEOUT,
        tokio::task::spawn_blocking(move || transport.exchange(frame)),
    )
    .await
    .map_err(|_| failed(MicroVmStage::Stop, &expected_id))?
    .map_err(|_| failed(MicroVmStage::Stop, &expected_id))??;
    verify_profile_ack(&reply, id, &nonce, CONTROL_PROFILE_REVOKED, cli, sequence)?;
    services.records.profile_revoked(id.clone()).await
}

pub(super) fn profile_control_payload(prefix: &[u8], cli: &str) -> Vec<u8> {
    let mut payload = Vec::with_capacity(prefix.len() + cli.len());
    payload.extend_from_slice(prefix);
    payload.extend_from_slice(cli.as_bytes());
    payload
}

fn checked_lane_environment(command: &GuestCommandSpec, allowed: &[&str]) -> Result<()> {
    let reference = launch_descriptor(&command.input, &command.stdin)?;
    let actual = command.environment.iter().map(|(name, _)| name.as_str()).collect::<BTreeSet<_>>();
    let mut expected = allowed.iter().copied().collect::<BTreeSet<_>>();
    if let Some(reference) = &reference {
        expected.insert(STAGED_CONFLICT_BUNDLE_PATH_ENV);
        if !command.environment.iter().any(|(name, value)| {
            name == STAGED_CONFLICT_BUNDLE_PATH_ENV && value == &reference.path
        }) {
            return Err(refused(
                MicroVmStage::Preflight,
                MicroVmRefusal::InvalidGuestLaunchEnvironment,
            ));
        }
    }
    if command.environment.len() != expected.len() || actual != expected {
        return Err(refused(
            MicroVmStage::Preflight,
            MicroVmRefusal::InvalidGuestLaunchEnvironment,
        ));
    }
    Ok(())
}

pub(super) fn guest_key_command(command: &GuestCommandSpec) -> Result<GuestCommandSpec> {
    let invalid =
        || refused(MicroVmStage::Preflight, MicroVmRefusal::InvalidGuestLaunchEnvironment);
    let (key, allowed): (&str, &[&str]) = match command.program {
        CODEX_PROGRAM => (CODEX_ENV_KEY, &[CODEX_ENV_KEY, GUEST_EGRESS_ACCOUNT_KEY]),
        CLAUDE_PROGRAM => {
            (CLAUDE_ENV_KEY, &[CLAUDE_ENV_KEY, GUEST_EGRESS_ACCOUNT_KEY, ANTHROPIC_BASE_URL_KEY])
        }
        _ => return Err(invalid()),
    };
    checked_lane_environment(command, allowed)?;
    if !command
        .environment
        .iter()
        .any(|(name, value)| name == key && value == GUEST_KEY_PLACEHOLDER)
    {
        return Err(invalid());
    }
    let mut guest = command.clone();
    guest.environment.retain(|(name, _)| name != GUEST_EGRESS_ACCOUNT_KEY);
    if command.program == CODEX_PROGRAM {
        guest
            .environment
            .push((CODEX_CA_CERTIFICATE_KEY.to_owned(), GUEST_CA_CERTIFICATE.to_owned()));
    }
    Ok(guest)
}

pub fn guest_subscription_command(
    command: &GuestCommandSpec,
    cli: &str,
) -> Result<GuestCommandSpec> {
    let (key, path, allowed): (&str, &str, &[&str]) = match cli {
        CODEX_CLI => {
            (CODEX_HOME_KEY, CODEX_GUEST_PROFILE, &[CODEX_HOME_KEY, GUEST_EGRESS_ACCOUNT_KEY])
        }
        CLAUDE_CLI => (
            CLAUDE_CONFIG_DIR_KEY,
            CLAUDE_GUEST_PROFILE,
            &[CLAUDE_CONFIG_DIR_KEY, GUEST_EGRESS_ACCOUNT_KEY, ANTHROPIC_BASE_URL_KEY],
        ),
        ANTIGRAVITY_CLI => ("", "", &[GUEST_EGRESS_ACCOUNT_KEY, ANTIGRAVITY_MCP_KEY]),
        _ => {
            return Err(refused(
                MicroVmStage::Preflight,
                MicroVmRefusal::InvalidGuestLaunchEnvironment,
            ));
        }
    };
    checked_lane_environment(command, allowed)?;
    let refresh_account = if cli == CODEX_CLI {
        let account = command
            .environment
            .iter()
            .find(|(name, _)| name == GUEST_EGRESS_ACCOUNT_KEY)
            .map(|(_, value)| value)
            .ok_or_else(|| {
                refused(MicroVmStage::Preflight, MicroVmRefusal::InvalidGuestLaunchEnvironment)
            })?;
        Some(AccountId::try_from(account.to_owned()).map_err(|_| {
            refused(MicroVmStage::Preflight, MicroVmRefusal::InvalidGuestLaunchEnvironment)
        })?)
    } else {
        None
    };
    let mut guest = command.clone();
    guest.environment.retain(|(name, _)| name.as_str() != GUEST_EGRESS_ACCOUNT_KEY);
    for (name, value) in &mut guest.environment {
        if name.as_str() == key {
            *value = path.to_owned();
        }
    }
    if let Some(account) = refresh_account {
        guest.environment.push((
            CODEX_REFRESH_TOKEN_URL_KEY.to_owned(),
            format!("{CODEX_REFRESH_GUEST_ROUTE}/{}/oauth/token", account.as_str()),
        ));
    }
    if cli == CODEX_CLI {
        guest
            .environment
            .push((CODEX_CA_CERTIFICATE_KEY.to_owned(), GUEST_CA_CERTIFICATE.to_owned()));
    }
    Ok(guest)
}

pub(super) fn append_guest_launch_arguments(
    command: &mut GuestCommandSpec,
    arguments: &[String],
) -> Result<()> {
    if command.program == CODEX_PROGRAM {
        if !command.arguments.last().is_some_and(|argument| argument == CODEX_STDIN_ARGUMENT) {
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::InvalidGuestProtocol));
        }
        let position = command.arguments.len() - 1;
        command.arguments.splice(position..position, arguments.iter().cloned());
    } else {
        command.arguments.extend(arguments.iter().cloned());
    }
    Ok(())
}

pub(super) fn append_guest_environment(
    command: &mut GuestCommandSpec,
    environment: &[(std::ffi::OsString, std::ffi::OsString)],
) -> Result<()> {
    for (name, value) in environment {
        let name = name.to_str().ok_or_else(|| {
            refused(MicroVmStage::Preflight, MicroVmRefusal::InvalidGuestLaunchEnvironment)
        })?;
        let value = value.to_str().ok_or_else(|| {
            refused(MicroVmStage::Preflight, MicroVmRefusal::InvalidGuestLaunchEnvironment)
        })?;
        if command.environment.iter().any(|(key, _)| key == name) {
            return Err(refused(
                MicroVmStage::Preflight,
                MicroVmRefusal::InvalidGuestLaunchEnvironment,
            ));
        }
        command.environment.push((name.to_owned(), value.to_owned()));
    }
    Ok(())
}
