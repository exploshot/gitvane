use std::time::Instant;

use gitvane_core::antigravity::SIGN_IN_CODE_WAIT;
use gitvane_core::model_providers::ModelProviderLoginStatus;

use crate::model::ManagedCommand;

const SECONDS_PER_MINUTE: u64 = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInAction {
    Edit(String),
    Send,
    Reopen,
    Restart,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInPhase {
    Waiting,
    Checking,
    Ended,
}

#[derive(Debug)]
struct Asked {
    account: String,
    restart: ManagedCommand,
    url: String,
    code: String,
    phase: SignInPhase,
    deadline: Instant,
}

#[derive(Debug, PartialEq, Eq)]
pub struct SignInView<'a> {
    pub code: &'a str,
    pub phase: SignInPhase,
    pub minutes_left: u64,
}

#[derive(Debug, Default)]
pub struct SignInPrompt {
    asked: Option<Asked>,
}

impl SignInPrompt {
    pub fn follow(
        &mut self,
        restart: &ManagedCommand,
        status: &ModelProviderLoginStatus,
        now: Instant,
    ) {
        let (Some(account), Some(url)) = (&status.account_id, &status.sign_in_url) else {
            return;
        };
        if self.asked.as_ref().is_some_and(|asked| asked.url == *url) {
            return;
        }
        self.asked = Some(Asked {
            account: account.clone(),
            restart: restart.clone(),
            url: url.clone(),
            code: String::new(),
            phase: SignInPhase::Waiting,
            deadline: now + SIGN_IN_CODE_WAIT,
        });
    }

    pub fn finish(&mut self, failed: bool) {
        match &mut self.asked {
            Some(asked) if failed => asked.phase = SignInPhase::Ended,
            _ => self.asked = None,
        }
    }

    pub fn view(&self, now: Instant) -> Option<SignInView<'_>> {
        self.asked.as_ref().map(|asked| SignInView {
            code: &asked.code,
            phase: asked.phase,
            minutes_left: asked
                .deadline
                .saturating_duration_since(now)
                .as_secs()
                .div_ceil(SECONDS_PER_MINUTE),
        })
    }

    pub fn act(&mut self, action: SignInAction) -> Option<ManagedCommand> {
        let asked = self.asked.as_mut()?;
        match action {
            SignInAction::Edit(code) => {
                asked.code = code;
                None
            }
            SignInAction::Send => {
                if asked.phase == SignInPhase::Ended || asked.code.trim().is_empty() {
                    return None;
                }
                asked.phase = SignInPhase::Checking;
                Some(ManagedCommand::SubmitModelCode {
                    account: asked.account.clone(),
                    code: std::mem::take(&mut asked.code).trim().to_owned(),
                })
            }
            SignInAction::Reopen => Some(ManagedCommand::OpenLink(asked.url.clone())),
            SignInAction::Restart => self.asked.take().map(|asked| asked.restart),
            SignInAction::Close => {
                let asked = self.asked.take()?;
                (asked.phase != SignInPhase::Ended)
                    .then(|| ManagedCommand::CancelModelLogin(asked.account))
            }
        }
    }
}
