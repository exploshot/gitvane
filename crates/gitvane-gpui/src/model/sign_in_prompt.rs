use std::collections::HashMap;
use std::time::Instant;

use gitvane_core::model_providers::{ModelProviderAccount, ModelProviderLoginStatus, SignInPlace};
use gitvane_core::vm_sign_in::{SIGN_IN_CODE_WAIT, checked_code, takes_pasted_code};
use shared_errors::{AgentRunError, Error};
use shared_types::account_registry::{AccountId, AccountToolKind};

use crate::copy;
use crate::model::{KeyText, ManagedCommand};

const SECONDS_PER_MINUTE: u64 = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelSignIn {
    pub account: String,
    pub tool: AccountToolKind,
    pub another: bool,
}

impl ModelSignIn {
    pub fn refused(error: &Error) -> Option<Self> {
        match error {
            Error::Dispatch { source, .. } => Self::refused(source),
            Error::AgentRun { reason: AgentRunError::VmSignInRequired { account, tool } } => {
                Some(Self { account: account.clone(), tool: *tool, another: false })
            }
            _ => None,
        }
    }

    pub fn again(accounts: &[ModelProviderAccount], id: &str) -> Option<Self> {
        let account = accounts.iter().find(|account| account.id == id)?;
        Some(Self { account: account.id.clone(), tool: account.tool, another: false })
    }

    pub fn beside_full(
        accounts: &[ModelProviderAccount],
        waiting: &[AccountToolKind],
        held: &HashMap<AccountId, usize>,
    ) -> Option<(Self, String)> {
        let full = accounts.iter().find(|account| {
            account.enabled
                && account.tool != AccountToolKind::Antigravity
                && waiting.contains(&account.tool)
                && account.vm_sign_ins.is_some_and(|count| {
                    count > 0
                        && held.iter().any(|(id, held)| id.as_str() == account.id && *held >= count)
                })
        })?;
        let request = Self { account: full.id.clone(), tool: full.tool, another: true };
        Some((request, full.label.clone()))
    }

    pub fn command(&self) -> ManagedCommand {
        ManagedCommand::SignInModel {
            account: self.account.clone(),
            tool: self.tool,
            place: SignInPlace::VirtualMachine { another: self.another },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInAction {
    Edit(KeyText),
    Send,
    Pick(usize),
    Reopen,
    CopyCode,
    Restart,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInPhase {
    Waiting,
    Choosing,
    Checking,
    Ended,
}

#[derive(Debug)]
struct Asked {
    account: String,
    tool: AccountToolKind,
    restart: ManagedCommand,
    url: String,
    device_code: Option<String>,
    code: KeyText,
    phase: SignInPhase,
    deadline: Instant,
    plans: Vec<String>,
    picked: Option<usize>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct SignInView<'a> {
    pub tool: AccountToolKind,
    pub device_code: Option<&'a str>,
    pub code: &'a str,
    pub phase: SignInPhase,
    pub minutes_left: u64,
    pub plans: &'a [String],
    pub picked: Option<usize>,
}

#[derive(Debug, Default)]
pub struct SignInPrompt {
    asked: Option<Asked>,
    dismissed: HashMap<String, String>,
}

impl SignInPrompt {
    pub fn follow(
        &mut self,
        restart: &ManagedCommand,
        status: &ModelProviderLoginStatus,
        now: Instant,
    ) {
        let (Some(account), Some(url), Some(tool)) =
            (&status.account_id, &status.sign_in_url, restart.sign_in_tool())
        else {
            return;
        };
        if let Some(asked) = &mut self.asked
            && asked.account == *account
        {
            if status.device_code.is_some() {
                asked.device_code.clone_from(&status.device_code);
            }
            if asked.plans.is_empty() && !status.plans.is_empty() {
                asked.plans.clone_from(&status.plans);
                asked.phase = SignInPhase::Choosing;
            }
        }
        let waits =
            self.asked.as_ref().is_some_and(|asked| asked.account != *account || asked.url == *url);
        if waits || self.dismissed.get(account) == Some(url) {
            return;
        }
        self.asked = Some(Asked {
            account: account.clone(),
            tool,
            restart: restart.clone(),
            url: url.clone(),
            device_code: status.device_code.clone(),
            code: KeyText::default(),
            phase: SignInPhase::Waiting,
            deadline: now + SIGN_IN_CODE_WAIT,
            plans: Vec::new(),
            picked: None,
        });
    }

    pub fn finish(&mut self, account: &str, failed: bool) {
        self.dismissed.remove(account);
        if self.asked.as_ref().is_none_or(|asked| asked.account != account) {
            return;
        }
        match &mut self.asked {
            Some(asked) if failed => {
                asked.phase = SignInPhase::Ended;
                asked.code = KeyText::default();
            }
            _ => self.asked = None,
        }
    }

    pub fn view(&self, now: Instant) -> Option<SignInView<'_>> {
        self.asked.as_ref().map(|asked| SignInView {
            tool: asked.tool,
            device_code: asked.device_code.as_deref(),
            code: asked.code.as_str(),
            phase: asked.phase,
            minutes_left: asked
                .deadline
                .saturating_duration_since(now)
                .as_secs()
                .div_ceil(SECONDS_PER_MINUTE),
            plans: &asked.plans,
            picked: asked.picked,
        })
    }

    pub fn act(&mut self, action: SignInAction) -> Option<ManagedCommand> {
        let asked = self.asked.as_mut()?;
        match action {
            SignInAction::Edit(code) => {
                if asked.phase == SignInPhase::Waiting {
                    asked.code = code;
                }
                None
            }
            SignInAction::Pick(plan) => {
                if asked.phase == SignInPhase::Choosing && plan < asked.plans.len() {
                    asked.picked = Some(plan);
                }
                None
            }
            SignInAction::Send if asked.phase == SignInPhase::Choosing => {
                let number = asked.picked? + 1;
                asked.phase = SignInPhase::Checking;
                Some(ManagedCommand::SubmitModelCode {
                    account: asked.account.clone(),
                    code: KeyText::from(number.to_string()),
                })
            }
            SignInAction::Send => {
                if asked.phase != SignInPhase::Waiting
                    || !takes_pasted_code(asked.tool)
                    || asked.code.as_str().trim().is_empty()
                {
                    return None;
                }
                let code = KeyText::from(asked.code.as_str().trim().to_owned());
                if checked_code(asked.tool, code.as_str()).is_ok() {
                    asked.phase = SignInPhase::Checking;
                    asked.code = KeyText::default();
                }
                Some(ManagedCommand::SubmitModelCode { account: asked.account.clone(), code })
            }
            SignInAction::CopyCode => asked
                .device_code
                .clone()
                .map(|code| ManagedCommand::CopyText(code, copy::COPIED_CODE.as_str())),
            SignInAction::Reopen => Some(ManagedCommand::OpenLink(asked.url.clone())),
            SignInAction::Restart => self.asked.take().map(|asked| asked.restart),
            SignInAction::Close => {
                let asked = self.asked.take()?;
                if asked.phase == SignInPhase::Ended {
                    return None;
                }
                self.dismissed.insert(asked.account.clone(), asked.url);
                Some(ManagedCommand::CancelModelLogin(asked.account))
            }
        }
    }
}
