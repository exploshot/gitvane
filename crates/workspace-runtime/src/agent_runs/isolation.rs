use shared_types::flow::{FlowDefinition, FlowNode, FlowNodeType};

use crate::flow_spending::FlowSpending;
use crate::flows::FlowAgent;

use super::*;
use shared_types::account_registry::KeyAccountUse;

fn only_account<'a>(
    accounts: &[&'a AccountProfile],
    matches: impl Fn(&AccountProfile) -> bool,
) -> Option<&'a AccountProfile> {
    let mut matching = accounts.iter().copied().filter(|account| matches(account));
    matching.next().filter(|_| matching.next().is_none())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IsolationPreflight {
    pub backend: Option<IsolationClass>,
    pub refusal: Option<MicroVmRefusal>,
    pub spending: FlowSpending,
}

impl IsolationPreflight {
    pub fn ready(&self) -> bool {
        self.backend.is_some()
    }
}

fn agent_kind(node: FlowNodeType) -> Option<RunKind> {
    match node {
        FlowNodeType::AgentsPlan => Some(RunKind::LocalTask),
        FlowNodeType::AgentsRun => Some(RunKind::Author),
        FlowNodeType::AgentsReview => Some(RunKind::Reviewer),
        FlowNodeType::PackageReceived
        | FlowNodeType::ControlRetry
        | FlowNodeType::ControlAttention
        | FlowNodeType::DeliveryHarvest
        | FlowNodeType::DeliveryIntegrate
        | FlowNodeType::ReleaseFetch
        | FlowNodeType::ReleasePromote
        | FlowNodeType::ReleaseTag
        | FlowNodeType::ReleasePush
        | FlowNodeType::ReleaseCommand
        | FlowNodeType::DeliveryCleanup => None,
    }
}

type Selection = (Result<IsolationClass>, Option<MicroVmRefusal>);

impl RunServices {
    pub(crate) fn input_for_agent(
        &self,
        kind: RunKind,
        agent: &FlowAgent,
        input: AgentRunInput,
    ) -> Result<AgentRunInput> {
        let input = agent.select(input);
        match agent {
            FlowAgent::Automatic | FlowAgent::Account(_) => self.pin_run_cli(kind, input),
            FlowAgent::Chosen { .. } => Ok(input),
        }
    }

    fn chosen_agent(&self, node: &FlowNode) -> Result<Option<AgentRunInput>> {
        let Some(value) = node.settings.provider.as_deref() else {
            return Ok(None);
        };
        let agent = FlowAgent::parse(value)?;
        if agent == FlowAgent::Automatic {
            return Ok(None);
        }
        let input = AgentRunInput::new(BoundedText::new(node.label.clone())?, Vec::new())?;
        self.input_for_agent(RunKind::Author, &agent, input).map(Some)
    }

    pub fn flow_isolation_preflight(
        &self,
        definition: &FlowDefinition,
        path: &str,
    ) -> Result<IsolationPreflight> {
        let mut preflight = IsolationPreflight {
            backend: Some(self.resolve_isolation_choice_for_path(path)?),
            refusal: None,
            spending: FlowSpending::of(
                definition,
                &self.store.load_configured_account_registry()?,
            )?,
        };
        for node in &definition.nodes {
            let Some(kind) = agent_kind(node.kind) else {
                continue;
            };
            let chosen = self.chosen_agent(node)?;
            let (selected, refusal) = self.admit_isolation(kind, chosen.as_ref(), path)?;
            preflight = IsolationPreflight { backend: selected.ok(), refusal, ..preflight };
            if !preflight.ready() {
                break;
            }
        }
        Ok(preflight)
    }

    pub(crate) fn admit_chosen_agents(
        &self,
        definition: &FlowDefinition,
        path: &str,
    ) -> Result<()> {
        for node in &definition.nodes {
            let Some(input) = self.chosen_agent(node)? else {
                continue;
            };
            let cli = self.cli_for_run(RunKind::Author, Some(&input))?;
            self.effective_isolation_for(RunKind::Author, Some(&input), path)?;
            if self.account_lanes_configured() {
                let tool = tool_for_cli(cli);
                let registry = self.store.load_configured_account_registry()?;
                if !registry.accounts().iter().any(|account| {
                    account.tool == tool && input.account_pin().is_none_or(|pin| pin == &account.id)
                }) {
                    return Err(run_error(AgentRunError::PoolNoAccounts));
                }
            }
        }
        Ok(())
    }

    pub fn select_runner(&self, isolation: IsolationClass) -> Result<Arc<dyn AgentRunner>> {
        self.select_backend(isolation).map(|(runner, _)| runner)
    }

    pub(super) fn select_backend(
        &self,
        isolation: IsolationClass,
    ) -> Result<(Arc<dyn AgentRunner>, Arc<RunLifecycle>)> {
        if isolation == IsolationClass::MicroVm {
            self.refresh_micro_vm()?;
            if let Some(reason) = self.micro_vm_refusal() {
                return Err(run_error(AgentRunError::IsolationUnavailable {
                    required: isolation.to_string(),
                    micro_vm_refusal: Some(reason),
                }));
            }
        }
        let backend = self.backend.borrow();
        let runner = backend.runner_for(isolation).ok_or_else(|| {
            run_error(AgentRunError::IsolationUnavailable {
                required: isolation.to_string(),
                micro_vm_refusal: self.micro_vm_refusal(),
            })
        })?;
        let lifecycle = backend.lifecycle_for(isolation).ok_or_else(persistence)?;
        Ok((runner, lifecycle))
    }

    pub fn set_micro_vm_refusal(&mut self, reason: Option<MicroVmRefusal>) {
        self.backend.send_modify(|backend| backend.micro_vm_refusal = reason);
    }

    pub(super) fn micro_vm_runner_attached(&self) -> bool {
        self.backend.borrow().micro_vm.is_some()
    }

    pub(super) fn micro_vm(&self) -> Option<Arc<agents::microvm::session::MicroVmRunner>> {
        self.backend.borrow().micro_vm.clone()
    }

    pub(super) fn micro_vm_refusal(&self) -> Option<MicroVmRefusal> {
        self.backend.borrow().micro_vm_refusal
    }

    pub(super) fn refresh_micro_vm(&self) -> Result<()> {
        let Some(redetector) = &self.micro_vm_redetector else {
            return Ok(());
        };
        let _redetecting = self.redetect_lock.lock().map_err(|_| persistence())?;
        let current = self.backend.borrow();
        let digest =
            current.manifest_digest.as_deref().filter(|_| current.micro_vm_refusal.is_none());
        let detection = redetector(digest);
        drop(current);
        match detection {
            MicroVmDetection::Refused(reason) => {
                self.backend.send_modify(|backend| backend.micro_vm_refusal = Some(reason));
            }
            MicroVmDetection::Available(runner) => {
                self.backend.send_modify(|backend| backend.attach_micro_vm(&self.store, runner));
            }
            MicroVmDetection::Unchanged => {}
        }
        Ok(())
    }

    pub fn recorded_micro_vm_refusal(&self) -> Option<MicroVmRefusal> {
        self.micro_vm_refusal()
    }

    pub(super) fn admit_launch(
        &self,
        class: IsolationClass,
        cli: AgentCli,
    ) -> Result<agents::GuestRunLaunch> {
        self.select_runner(class)?;
        self.resolve_run_launch(class, cli)
    }

    fn admit_isolation(
        &self,
        kind: RunKind,
        input: Option<&AgentRunInput>,
        path: &str,
    ) -> Result<Selection> {
        let cli = self.cli_for_run(kind, input)?;
        let class = self.resolve_isolation_choice_for_path(path)?;
        match (self.admit_launch(class, cli), class) {
            (Ok(_), _) => Ok((Ok(class), None)),
            (Err(error @ Error::MicroVmRefused { reason, .. }), IsolationClass::MicroVm) => {
                Ok((Err(error), Some(reason)))
            }
            (
                Err(
                    error @ Error::AgentRun {
                        reason: AgentRunError::IsolationUnavailable { micro_vm_refusal, .. },
                    },
                ),
                IsolationClass::MicroVm,
            ) => {
                let reason = micro_vm_refusal.or(Some(MicroVmRefusal::RunnerUnavailable));
                Ok((Err(error), reason))
            }
            (Err(error), _) => Err(error),
        }
    }

    pub fn effective_isolation_for(
        &self,
        kind: RunKind,
        input: Option<&AgentRunInput>,
        path: &str,
    ) -> Result<IsolationClass> {
        self.admit_isolation(kind, input, path)?.0
    }

    pub fn local_reviewer_available(&self, path: &str) -> Result<bool> {
        Ok(self.local_reviewer_refusal(path)?.is_none())
    }

    pub fn local_reviewer_refusal(&self, path: &str) -> Result<Option<Error>> {
        let account_pool_missing =
            self.require_account_pool && self.current_account_pool()?.is_none();
        match self.effective_isolation_for(RunKind::Reviewer, None, path) {
            Ok(_) if account_pool_missing => Ok(Some(run_error(AgentRunError::PoolNoAccounts))),
            Ok(_) if self.mcp_host.is_none() => Ok(Some(isolation_unavailable())),
            Ok(_) => Ok(None),
            Err(
                refusal @ (Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } }
                | Error::MicroVmRefused { .. }),
            ) => Ok(Some(refusal)),
            Err(error) => Err(error),
        }
    }

    pub(super) fn cli_for_run(
        &self,
        kind: RunKind,
        input: Option<&AgentRunInput>,
    ) -> Result<AgentCli> {
        if let Some(cli) = input.and_then(AgentRunInput::selected_cli) {
            return Ok(cli);
        }
        let settings = crate::operational_settings::app_settings(self.store.as_ref())?;
        crate::operational_settings::cli_for_role(&settings, kind)
    }

    pub(super) fn model_for(&self, cli: AgentCli) -> Result<ModelField> {
        let settings = crate::operational_settings::app_settings(self.store.as_ref())?;
        crate::operational_settings::model_for_cli(&settings, cli)
    }

    pub(super) fn chosen_antigravity_account(&self, input: AgentRunInput) -> Result<AgentRunInput> {
        if input.selected_cli() != Some(AgentCli::Antigravity) || input.account_pin().is_some() {
            return Ok(input);
        }
        let registry = self.store.load_configured_account_registry()?;
        let accounts: Vec<&AccountProfile> = registry
            .accounts()
            .iter()
            .filter(|account| account.enabled && account.tool == AccountToolKind::Antigravity)
            .collect();
        if accounts.is_empty() {
            return Err(run_error(AgentRunError::PoolNoAccounts));
        }
        let chosen = only_account(&accounts, |_| true)
            .or_else(|| {
                only_account(&accounts, |account| account.key_account_use == KeyAccountUse::First)
            })
            .or_else(|| only_account(&accounts, |account| !account.paid_by_key()))
            .ok_or(Error::MicroVmRefused {
                stage: MicroVmStage::Preflight,
                reason: MicroVmRefusal::AccountChoiceRequired,
            })?;
        Ok(input.with_account_pin(chosen.id.clone()))
    }

    pub fn pin_run_cli(&self, kind: RunKind, input: AgentRunInput) -> Result<AgentRunInput> {
        let pinned = self.pinned_account(&input)?;
        let cli = match &pinned {
            Some(account) => cli_for_tool(account.tool),
            None if input.selected_cli() == Some(AgentCli::Antigravity) => return Ok(input),
            None => self.cli_for_run(kind, None)?,
        };
        let input = match input.selected_cli() {
            Some(original) if original != cli => {
                without_model(&input, pinned.as_ref().map(|account| &account.id))?
            }
            _ => input,
        };
        Ok(input.with_selected_cli(cli))
    }

    pub(super) fn pinned_account(&self, input: &AgentRunInput) -> Result<Option<AccountProfile>> {
        let Some(pin) = input.account_pin() else {
            return Ok(None);
        };
        let registry = self.store.load_configured_account_registry()?;
        Ok(registry.accounts().iter().find(|account| &account.id == pin).cloned())
    }

    pub(super) fn resolve_run_launch(
        &self,
        class: IsolationClass,
        cli: AgentCli,
    ) -> Result<agents::GuestRunLaunch> {
        let launch = self.current_launch()?;
        match class {
            IsolationClass::Host => launch.with_installed_guest_image(),
            IsolationClass::MicroVm => launch,
        }
        .resolve_guest_run(cli)
    }
}
