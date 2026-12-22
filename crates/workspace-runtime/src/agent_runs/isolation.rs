use shared_types::flow::{FlowDefinition, FlowNode, FlowNodeType};

use crate::flows::FlowAgent;

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IsolationPreflight {
    pub backend: Option<IsolationClass>,
    pub refusal: Option<MicroVmRefusal>,
    pub sandbox_opt_in: bool,
}

impl IsolationPreflight {
    pub fn ready(&self) -> bool {
        match self.backend {
            Some(IsolationClass::MicroVm) => true,
            Some(IsolationClass::OsSandbox) => self.sandbox_opt_in,
            Some(IsolationClass::DirectProcess) | None => false,
        }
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
        | FlowNodeType::DeliveryCleanup => None,
    }
}

fn chosen_agent(node: &FlowNode) -> Result<Option<(AgentCli, AgentRunInput)>> {
    let Some(value) = node.settings.provider.as_deref() else {
        return Ok(None);
    };
    let agent = FlowAgent::parse(value)?;
    let Some(cli) = agent.cli() else {
        return Ok(None);
    };
    let input = AgentRunInput::new(BoundedText::new(node.label.clone())?, Vec::new())?;
    Ok(Some((cli, agent.select(input))))
}

type Selection = (Result<IsolationClass>, Option<MicroVmRefusal>);

fn refused(error: Error) -> Result<Selection> {
    match error {
        Error::MicroVmRefused { reason, .. } => Ok((Err(error), Some(reason))),
        other => Err(other),
    }
}

impl RunServices {
    pub fn flow_isolation_preflight(
        &self,
        repository: &Path,
        definition: &FlowDefinition,
    ) -> Result<IsolationPreflight> {
        let mut preflight = IsolationPreflight {
            backend: Some(IsolationClass::MicroVm),
            refusal: None,
            sandbox_opt_in: false,
        };
        for node in &definition.nodes {
            let Some(kind) = agent_kind(node.kind) else {
                continue;
            };
            let chosen = chosen_agent(node)?;
            let (selected, refusal) =
                self.admit_isolation(kind, chosen.as_ref().map(|(_, input)| input))?;
            let backend = selected.ok();
            if backend == Some(IsolationClass::MicroVm) {
                continue;
            }
            let sandbox_opt_in = backend == Some(IsolationClass::OsSandbox)
                && self.os_sandbox_opted_in(repository)?;
            preflight = IsolationPreflight { backend, refusal, sandbox_opt_in };
            if !preflight.ready() {
                break;
            }
        }
        Ok(preflight)
    }

    pub(crate) fn admit_chosen_agents(&self, definition: &FlowDefinition) -> Result<()> {
        for node in &definition.nodes {
            let Some((cli, input)) = chosen_agent(node)? else {
                continue;
            };
            let isolation = self.effective_isolation_for(RunKind::Author, Some(&input))?;
            self.resolve_run_launch(isolation, cli)?;
            if isolation == IsolationClass::MicroVm && self.account_lanes_configured() {
                let tool = tool_for_cli(cli);
                let registry = self.store.load_configured_account_registry()?;
                if !registry.accounts().iter().any(|account| account.tool == tool) {
                    return Err(run_error(AgentRunError::PoolNoAccounts));
                }
            }
        }
        Ok(())
    }

    fn os_sandbox_opted_in(&self, repository: &Path) -> Result<bool> {
        let admission = self.scope.admit(repository)?;
        self.scope.require_granted_common_directory(admission.common())?;
        Ok(crate::repository_settings::read(self.store.as_ref(), admission.common())?
            .os_sandbox_agents())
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
                micro_vm_refusal: self.recorded_refusal_for(isolation),
            })
        })?;
        let lifecycle = backend.lifecycle_for(isolation).ok_or_else(persistence)?;
        #[cfg(feature = "test-support")]
        if isolation == IsolationClass::DirectProcess {
            return Ok((runner, lifecycle));
        }
        if !matches!(isolation, IsolationClass::MicroVm | IsolationClass::OsSandbox) {
            return Err(isolation_unavailable());
        }
        Ok((runner, lifecycle))
    }

    pub fn set_micro_vm_refusal(&mut self, reason: Option<MicroVmRefusal>) {
        self.backend.send_modify(|backend| backend.micro_vm_refusal = reason);
    }

    pub(super) fn runner(&self) -> Arc<dyn AgentRunner> {
        Arc::clone(&self.backend.borrow().runner)
    }

    pub(super) fn runner_configured(&self) -> bool {
        self.backend.borrow().runner_configured
    }

    pub(super) fn micro_vm_runner_attached(&self) -> bool {
        self.backend.borrow().micro_vm_runner_attached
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

    pub(super) fn recorded_refusal_for(&self, isolation: IsolationClass) -> Option<MicroVmRefusal> {
        match isolation {
            IsolationClass::MicroVm => self.micro_vm_refusal(),
            IsolationClass::DirectProcess | IsolationClass::OsSandbox => None,
        }
    }

    fn select_isolation(&self, kind: RunKind, input: Option<&AgentRunInput>) -> Result<Selection> {
        let cli = self.cli_for_run(kind, input)?;
        let (unavailable, fallback_reason) = match self.select_runner(IsolationClass::MicroVm) {
            Ok(_) => {
                return match self.current_launch()?.resolve_guest_run(cli) {
                    Ok(_) => Ok((Ok(IsolationClass::MicroVm), None)),
                    Err(error) => refused(error),
                };
            }
            Err(error) => match &error {
                Error::AgentRun {
                    reason: AgentRunError::IsolationUnavailable { micro_vm_refusal, .. },
                } => {
                    let reason = micro_vm_refusal.or(Some(MicroVmRefusal::RunnerUnavailable));
                    (error, reason)
                }
                _ => return Err(error),
            },
        };
        match self.current_launch()?.resolve_configured_local_task() {
            Ok(_) => {}
            Err(Error::MicroVmRefused { reason: MicroVmRefusal::MissingLaunchProfile, .. }) => {
                return Ok((Err(unavailable), fallback_reason));
            }
            Err(error) => return refused(error),
        }
        match self.select_runner(IsolationClass::OsSandbox) {
            Ok(_) => Ok((Ok(IsolationClass::OsSandbox), fallback_reason)),
            Err(Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } }) => {
                Ok((Err(unavailable), fallback_reason))
            }
            Err(error) => Err(error),
        }
    }

    fn admit_isolation(&self, kind: RunKind, input: Option<&AgentRunInput>) -> Result<Selection> {
        let selection = self.select_isolation(kind, input)?;
        if !matches!(selection.0, Ok(IsolationClass::MicroVm)) {
            return Ok(selection);
        }
        match self.validate_micro_vm_model(self.cli_for_run(kind, input)?, input) {
            Ok(()) => Ok(selection),
            Err(error) => refused(error),
        }
    }

    pub fn isolation_status_for(
        &self,
        kind: RunKind,
        input: Option<&AgentRunInput>,
    ) -> Result<(Option<IsolationClass>, Option<MicroVmRefusal>)> {
        let (selected, refusal) = self.select_isolation(kind, input)?;
        Ok((selected.ok(), refusal))
    }

    pub fn effective_isolation(&self) -> Result<IsolationClass> {
        self.effective_isolation_for(RunKind::Reviewer, None)
    }

    pub fn effective_isolation_for(
        &self,
        kind: RunKind,
        input: Option<&AgentRunInput>,
    ) -> Result<IsolationClass> {
        self.admit_isolation(kind, input)?.0
    }

    pub fn local_reviewer_available(&self) -> Result<bool> {
        let account_pool_available =
            !self.require_account_pool || self.current_account_pool()?.is_some();
        let isolation = match self.effective_isolation() {
            Ok(isolation) => isolation,
            Err(Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } }) => {
                return Ok(false);
            }
            Err(Error::MicroVmRefused { .. }) => return Ok(false),
            Err(error) => return Err(error),
        };
        let cli = self.cli_for_run(RunKind::Reviewer, None)?;
        match self.resolve_run_launch(isolation, cli) {
            Ok(_) => {}
            Err(Error::MicroVmRefused { reason: MicroVmRefusal::MissingLaunchProfile, .. }) => {
                return Ok(false);
            }
            Err(error) => return Err(error),
        }
        Ok(self.mcp_host.is_some() && account_pool_available)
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
            .ok_or_else(|| run_error(AgentRunError::ModelRequired))
    }

    pub(super) fn chosen_antigravity_account(&self, input: AgentRunInput) -> Result<AgentRunInput> {
        if input.selected_cli() != Some(AgentCli::Antigravity) || input.account_pin().is_some() {
            return Ok(input);
        }
        let registry = self.store.load_configured_account_registry()?;
        let mut accounts = registry
            .accounts()
            .iter()
            .filter(|account| account.enabled && account.tool == AccountToolKind::Antigravity);
        match (accounts.next(), accounts.next()) {
            (Some(account), None) => Ok(input.with_account_pin(account.id.clone())),
            (None, _) => Err(run_error(AgentRunError::PoolNoAccounts)),
            (Some(_), Some(_)) => Err(Error::MicroVmRefused {
                stage: MicroVmStage::Preflight,
                reason: MicroVmRefusal::AccountChoiceRequired,
            }),
        }
    }

    pub fn pin_run_cli(&self, kind: RunKind, input: AgentRunInput) -> Result<AgentRunInput> {
        let cli = self.cli_for_run(kind, None)?;
        let input = match input.selected_cli() {
            Some(original) if original != cli => {
                let pin = match input.account_pin() {
                    Some(pin) => {
                        let registry = self.store.load_configured_account_registry()?;
                        let tool = tool_for_cli(cli);
                        let bound =
                            registry.accounts().iter().any(|a| &a.id == pin && a.tool == tool);
                        bound.then_some(pin)
                    }
                    None => None,
                };
                without_model(&input, pin)?
            }
            _ => input,
        };
        Ok(input.with_selected_cli(cli))
    }

    pub(super) fn validate_micro_vm_model(
        &self,
        cli: AgentCli,
        input: Option<&AgentRunInput>,
    ) -> Result<()> {
        if !self.micro_vm_runner_attached()
            || input.and_then(AgentRunInput::provider_model).is_some()
        {
            return Ok(());
        }
        let settings = crate::operational_settings::app_settings(self.store.as_ref())?;
        if crate::operational_settings::model_for_cli(&settings, cli).is_none() {
            return Err(Error::MicroVmRefused {
                stage: MicroVmStage::Preflight,
                reason: MicroVmRefusal::MissingModel,
            });
        }
        Ok(())
    }

    pub(super) fn resolve_run_launch(
        &self,
        isolation: IsolationClass,
        cli: AgentCli,
    ) -> Result<agents::RunLaunch> {
        match isolation {
            IsolationClass::OsSandbox => self
                .current_launch()?
                .resolve_configured_local_task()
                .map(agents::RunLaunch::HostProcess),
            IsolationClass::MicroVm => {
                self.current_launch()?.resolve_guest_run(cli).map(agents::RunLaunch::Guest)
            }
            IsolationClass::DirectProcess => self
                .current_launch()?
                .resolve_configured_local_task()
                .map(agents::RunLaunch::HostProcess)
                .map_err(|error| match error {
                    Error::MicroVmRefused {
                        reason: MicroVmRefusal::MissingLaunchProfile, ..
                    } => isolation_unavailable(),
                    error => error,
                }),
        }
    }
}
