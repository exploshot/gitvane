use super::*;

fn checked_lane_environment(command: &GuestCommandSpec, allowed: &[&str]) -> Result<()> {
    let reference = launch_descriptor(&command.input, &command.stdin)?;
    let actual = command.environment.iter().map(|(name, _)| name.as_str()).collect::<BTreeSet<_>>();
    let mut expected = allowed.iter().copied().collect::<BTreeSet<_>>();
    if let Some(reference) = &reference {
        expected.insert(STAGED_CONFLICT_BUNDLE_PATH_ENV);
        if !command.environment.iter().any(|(name, value)| {
            name == STAGED_CONFLICT_BUNDLE_PATH_ENV && value == &reference.path
        }) {
            return Err(invalid_launch_environment());
        }
    }
    if command.environment.len() != expected.len() || actual != expected {
        return Err(invalid_launch_environment());
    }
    Ok(())
}

fn with_file_tools_key<'a>(command: &GuestCommandSpec, allowed: &[&'a str]) -> Vec<&'a str> {
    let file_tools = command.program == ANTIGRAVITY_PROGRAM
        && command.environment.iter().any(|(name, value)| {
            name == ANTIGRAVITY_FILES_KEY
                && [ANTIGRAVITY_FILES_READ, ANTIGRAVITY_FILES_WRITE].contains(&value.as_str())
        });
    allowed.iter().copied().chain(file_tools.then_some(ANTIGRAVITY_FILES_KEY)).collect()
}

pub(super) fn guest_key_command(command: &GuestCommandSpec) -> Result<GuestCommandSpec> {
    let (key, allowed): (&str, &[&str]) = match command.program {
        CODEX_PROGRAM => (CODEX_ENV_KEY, &[CODEX_ENV_KEY, GUEST_EGRESS_ACCOUNT_KEY]),
        CLAUDE_PROGRAM => {
            (CLAUDE_ENV_KEY, &[CLAUDE_ENV_KEY, GUEST_EGRESS_ACCOUNT_KEY, ANTHROPIC_BASE_URL_KEY])
        }
        ANTIGRAVITY_PROGRAM => (
            GEMINI_ENV_KEY,
            &[GEMINI_ENV_KEY, GUEST_EGRESS_ACCOUNT_KEY, GEMINI_BASE_URL_KEY, ANTIGRAVITY_MCP_KEY],
        ),
        _ => return Err(invalid_launch_environment()),
    };
    checked_lane_environment(command, &with_file_tools_key(command, allowed))?;
    if !command
        .environment
        .iter()
        .any(|(name, value)| name == key && value == GUEST_KEY_PLACEHOLDER)
    {
        return Err(invalid_launch_environment());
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

pub fn guest_subscription_command(command: &GuestCommandSpec) -> Result<GuestCommandSpec> {
    let allowed: &[&str] = match command.program {
        CODEX_PROGRAM => &[GUEST_EGRESS_ACCOUNT_KEY, CODEX_FILES_KEY],
        CLAUDE_PROGRAM => &[GUEST_EGRESS_ACCOUNT_KEY],
        ANTIGRAVITY_PROGRAM => &[GUEST_EGRESS_ACCOUNT_KEY, ANTIGRAVITY_MCP_KEY],
        _ => return Err(invalid_launch_environment()),
    };
    checked_lane_environment(command, &with_file_tools_key(command, allowed))?;
    if command.environment.iter().any(|(name, value)| {
        name == CODEX_FILES_KEY && ![CODEX_FILES_READ, CODEX_FILES_WRITE].contains(&value.as_str())
    }) {
        return Err(invalid_launch_environment());
    }
    let mut guest = command.clone();
    guest.environment.retain(|(name, _)| name != GUEST_EGRESS_ACCOUNT_KEY);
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
        let name = name.to_str().ok_or_else(invalid_launch_environment)?;
        let value = value.to_str().ok_or_else(invalid_launch_environment)?;
        if command.environment.iter().any(|(key, _)| key == name) {
            return Err(invalid_launch_environment());
        }
        command.environment.push((name.to_owned(), value.to_owned()));
    }
    Ok(())
}

fn invalid_launch_environment() -> Error {
    refused(MicroVmStage::Preflight, MicroVmRefusal::InvalidGuestLaunchEnvironment)
}
