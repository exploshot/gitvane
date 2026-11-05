import { describe, expect, it } from 'vitest'

import flowWorkspace from '@/composables/useFlowWorkspace.ts?raw'
import flowDesigner from '@/composables/useFlowDesigner.ts?raw'
import flowOperations from '@/stores/flowWorkspaceOperations.ts?raw'
import historyPanel from '@/components/organisms/GcAgentHistoryPanel.vue?raw'
import agentRuns from '@/stores/agentRuns.ts?raw'
import agentRunConstants from '@/constants/agentRuns.ts?raw'
import repositoryRefresh from '@/constants/repositoryRefresh.ts?raw'
import repositoryCommandConstants from '@/constants/repositoryCommands.ts?raw'
import repository from '@/stores/repository.ts?raw'
import stackView from '@/constants/stackView.ts?raw'
import stacks from '@/stores/stacks.ts?raw'
import worktreeViewPersistence from '@/stores/worktreeViewPersistence.ts?raw'
import persistenceComposable from '@/composables/useWorktreeViewPersistence.ts?raw'
import repositoryViewState from '@/composables/useRepositoryViewState.ts?raw'
import submoduleConstants from '@/constants/submodules.ts?raw'
import submoduleOperations from '@/stores/submoduleOperations.ts?raw'
import viewStateConstants from '@/constants/worktreeViewPersistence.ts?raw'
import worktreeConstants from '@/constants/worktrees.ts?raw'
import worktreeInspection from '@/stores/worktreeInspectionOperations.ts?raw'
import repositoryCommands from '@/composables/useRepositoryCommands.ts?raw'
import remoteWorkers from '@/stores/remoteWorkers.ts?raw'
import backgroundTasks from '@/stores/backgroundTasks.ts?raw'
import remoteDirectoryBrowser from '@/composables/useRemoteDirectoryBrowser.ts?raw'
import sshConfigHosts from '@/composables/useSshConfigHosts.ts?raw'
import remoteDiscoveryOperations from '@/stores/remoteDiscoveryOperations.ts?raw'
import backgroundTaskHandle from '@/composables/useBackgroundTaskHandle.ts?raw'
import repositoryInsights from '@/stores/repositoryInsights.ts?raw'
import oidConstants from '@/constants/oid.ts?raw'
import fetchOutcome from '@/composables/fetchOutcome.ts?raw'
import pushWarnings from '@/composables/pushWarnings.ts?raw'

describe('NGG-1948 failure ownership', () => {
  it('routes flow notices through owning actions', () => {
    expect(flowWorkspace).not.toContain('observeNotices(')
    expect(flowWorkspace).toContain('flowOperations.loadExecutions(')
    expect(flowWorkspace).toContain('flowOperations.loadRunReceipts(')
    expect(flowWorkspace).toContain('flowOperations.loadLinkedExecution(')
    expect(flowWorkspace).toContain('flowOperations.recordRunHistory(')
    expect(flowOperations).toContain('recordExecutionFailures(executions)')
    expect(flowOperations).toContain('backgroundTasks.warn({ kind: \'component-progress\'')
  })

  it('keeps flow API operations in named store actions', () => {
    expect(flowWorkspace).not.toContain("from '@/api/flows'")
    expect(flowWorkspace).not.toContain('runWorkspaceOperation')
    expect(flowDesigner).not.toContain('runDesignerOperation')
    expect(flowWorkspace).not.toContain('flowOperations.run(')
    expect(flowDesigner).not.toContain('flowOperations.run(')
    expect(flowDesigner).toContain("import { FlowApiError } from '@/api/flows'")

    const required = [
      'listLibrary', 'openFlowRecord', 'createFromBuiltin', 'importYaml',
      'duplicate', 'setArchived', 'saveDraftAndList', 'saveVersion',
      'startExecution', 'decideCheckpoint', 'validateDraft', 'renderYaml',
      'inspectYaml', 'exportVersionYaml', 'runSimulation',
    ]
    const actions = new Set([...flowOperations.matchAll(/^ {2}function (\w+)\(/gm)].map(match => match[1]))
    expect(actions.size).toBeGreaterThanOrEqual(15)
    expect(required.filter(action => !actions.has(action))).toEqual([])
    expect(flowOperations).toContain('return { listLibrary')
    expect(flowOperations).toContain('() => listFlows()')
    expect(flowOperations).toContain('() => getFlow(id)')
    expect(flowOperations).toContain('await saveFlowDraft(definition)')
    expect(flowOperations).toContain('() => startFlowExecution(flowId, version, packageValue)')
  })

  it('publishes model pool failures from the agent store', () => {
    expect(historyPanel).toContain('agentRuns.loadModelPool')
    expect(historyPanel).not.toContain('getModelPoolObservability')
    expect(historyPanel).not.toContain('observeNotices')
    expect(agentRuns).toContain('async function loadModelPool')
    expect(agentRuns).toContain('getModelPoolObservability(runId)')
    expect(backgroundTasks).toMatch(/function createStatusRequest[\s\S]*?publishMessage: false,[\s\S]*?function observeNotices/)
  })

  it('publishes remote discovery failures from the remote store', () => {
    expect(remoteDirectoryBrowser).toContain('operations.listDirectory')
    expect(sshConfigHosts).toContain('operations.listHosts')
    expect(remoteDirectoryBrowser).not.toContain('commands.listRemoteDirectory')
    expect(sshConfigHosts).not.toContain('messages.add')
    expect(remoteDiscoveryOperations).toContain('commands.listRemoteDirectory(request)')
    expect(remoteDiscoveryOperations).toContain('commands.listSshConfigHosts()')
    expect(backgroundTasks).toMatch(/function createTrackingHandle[\s\S]*?fail\(id, message, retry, false, code\)[\s\S]*?function dismiss/)
    expect(backgroundTaskHandle).toContain('createTrackingHandle()')
  })

  it('ignores superseded insights and shares full OID validation', () => {
    expect(repositoryInsights).toContain('isJobSuperseded(error)')
    expect(repositoryInsights).toContain('isJobSuperseded(reason)')
    expect(oidConstants).toContain('FULL_OID_PATTERN')
    expect(fetchOutcome).toContain('FULL_OID_PATTERN')
    expect(fetchOutcome).not.toContain('{40}')
    expect(pushWarnings).toContain('FULL_OID_PATTERN')
    expect(pushWarnings).not.toContain('{40}')
    expect(repositoryCommands).toContain('FULL_OID_PATTERN')
    expect(repositoryCommands).not.toContain('{40}')
  })

  it('publishes run history failures from the reading store', () => {
    expect(historyPanel).toContain('agentRuns.loadRunHistory(')
    expect(historyPanel).not.toContain('getAgentRunDetail(')
    expect(agentRuns).toContain('const detail = await getAgentRunDetail(')
    expect(agentRunConstants).toContain('AGENT_RUN_MESSAGE_IDENTITY')
    expect(agentRuns).toContain('AGENT_RUN_MESSAGE_IDENTITY.history(')
    expect(agentRuns).not.toContain("JSON.stringify(['agent-run-history'")
  })

  it('keeps repository command message identities in constants', () => {
    expect(repositoryCommandConstants).toContain('REPOSITORY_COMMAND_MESSAGE_IDENTITY')
    expect(repository).toContain('REPOSITORY_COMMAND_MESSAGE_IDENTITY.pull(')
    expect(repository).toContain('REPOSITORY_COMMAND_MESSAGE_IDENTITY.invalid(')
    expect(repository).toContain('REPOSITORY_COMMAND_MESSAGE_IDENTITY.refreshFailed(')
    expect(repository).toContain('REPOSITORY_COMMAND_MESSAGE_IDENTITY.completed(')
    expect(repository).not.toContain('key: `repository-command:')
    expect(repository).not.toContain('key: `${path}:${REPOSITORY_COMMAND_COPY.refreshFailed}`')
    expect(repository).not.toContain('key: `${path}:${REPOSITORY_COMMAND_COPY.completed}`')
  })

  it('keeps stack view message identities in constants', () => {
    expect(stackView).toContain('STACK_VIEW_MESSAGE_IDENTITY')
    expect(stacks).toContain('STACK_VIEW_MESSAGE_IDENTITY.trunkUnavailable(')
    expect(stacks).toContain('STACK_VIEW_MESSAGE_IDENTITY.importUnavailable(')
    expect(stacks).toContain('STACK_VIEW_MESSAGE_IDENTITY.projection(')
    expect(stacks).toContain('STACK_VIEW_MESSAGE_IDENTITY.projectionKind')
    expect(stacks).toContain('STACK_VIEW_MESSAGE_IDENTITY.name(')
    expect(stacks).not.toMatch(/key: `(?:stack-trunk|stack-import-unavailable|stack-projection|stack-name):/)
    expect(stacks).not.toContain("kind: 'stack-projection'")
  })

  it('keeps repository settings task identities in the constants module', () => {
    const identities = [...repositoryRefresh.matchAll(/(?:read|structuralMerge|osSandboxAgents): '(?:repository-settings-read|structural-merge-setting|os-sandbox-setting)'/g)]
    expect(identities).toHaveLength(3)
    expect(repository).toContain('identityKey: REPOSITORY_SETTINGS_TASK_IDENTITY.read')
    expect(repository).toContain('identityKey: REPOSITORY_SETTINGS_TASK_IDENTITY.structuralMerge')
    expect(repository).toContain('identityKey: REPOSITORY_SETTINGS_TASK_IDENTITY.osSandboxAgents')
    expect(repository).not.toMatch(/identityKey: '(?:repository-settings-read|structural-merge-setting|os-sandbox-setting)'/)
  })

  it('keeps stack creation failure identities in the constants module', () => {
    const identities = [...stackView.matchAll(/(?:name|branch): '(?:name|branch)'/g)]
    expect(identities).toHaveLength(2)
    expect(stacks).toContain('STACK_CREATE_FAILURE_IDENTITY.name')
    expect(stacks).toContain('STACK_CREATE_FAILURE_IDENTITY.branch')
    expect(stacks).not.toMatch(/recordStackUiFailure\(repoPath, STACK_VIEW_COPY.createStackProgress, '(?:name|branch)'/)
  })

  it('keeps persistence IO and failure publication in its store', () => {
    expect(worktreeViewPersistence).toContain('commands.getWorktreeViewState(path)')
    expect(worktreeViewPersistence).toContain('commands.patchWorktreeViewState(entry.patch)')
    expect(worktreeViewPersistence).toContain("publishFailure('save', path")
    expect(worktreeViewPersistence).toContain("publishFailure('restore', path")
    expect(persistenceComposable).not.toContain('commands.')
    expect(repositoryViewState).not.toContain('settleViewPersistenceFailure')
    expect(repositoryViewState).not.toContain('watch([viewStateError')
  })

  it('uses named identities for submodule failures', () => {
    expect(submoduleConstants).toContain('SUBMODULE_MESSAGE_IDENTITY')
    expect(submoduleOperations).toContain('SUBMODULE_MESSAGE_IDENTITY.failureKey(')
    expect(submoduleOperations).toContain('SUBMODULE_MESSAGE_IDENTITY.kind')
    expect(submoduleOperations).not.toContain('key: `submodule:${repository}:${operation}:${error.code}`')
    expect(submoduleOperations).not.toContain("kind: 'submodule-inspection'")
  })

  it('keeps submodule warning and worktree inspection identities in constants', () => {
    expect(submoduleOperations).toContain('SUBMODULE_MESSAGE_IDENTITY.issueKey(')
    expect(submoduleOperations).toContain('SUBMODULE_MESSAGE_IDENTITY.checkoutKey(')
    expect(submoduleOperations).not.toMatch(/key: `(?:submodule-issue|submodule-checkout|submodule-presence|submodule-truncation|submodule-dirty-truncated):/)
    expect(worktreeConstants).toContain('WORKTREE_INSPECTION_MESSAGE_IDENTITY')
    expect(worktreeInspection).toContain('WORKTREE_INSPECTION_MESSAGE_IDENTITY.key(')
    expect(worktreeInspection).toContain('WORKTREE_INSPECTION_MESSAGE_IDENTITY.kind')
    expect(worktreeInspection).not.toContain('`worktree-inspection:${subject}`')
  })

  it('routes remote command failures through repository actions', () => {
    expect(repositoryCommands).toContain('repository.fetchRepositoryRemote(')
    expect(repositoryCommands).toContain('repository.pullRepositoryBranch(')
    expect(repositoryCommands).not.toContain('taskFailed(')
    expect(repository).toContain('fetchRepositoryRemote(')
    expect(repository).toContain('pullRepositoryBranch(')
  })

  it('uses named identities for persisted-view failures', () => {
    expect(viewStateConstants).toContain('VIEW_STATE_FAILURE_IDENTITY')
    expect(viewStateConstants).toContain('VIEW_STATE_NOTICE_IDENTITY')
    expect(worktreeViewPersistence).toContain('VIEW_STATE_FAILURE_IDENTITY.key(')
    expect(worktreeViewPersistence).toContain('VIEW_STATE_NOTICE_IDENTITY.key(')
    expect(worktreeViewPersistence).toContain('VIEW_STATE_FAILURE_IDENTITY.kind')
    expect(worktreeViewPersistence).not.toContain('`workspace-view:${kind}:${path}`')
    expect(worktreeViewPersistence).not.toContain('`workspace-view:${++noticeSequence}:notice`')
    expect(worktreeViewPersistence).not.toContain("kind: 'workspace-restore'")
  })

  it('keeps repository grant identities in the constants module', () => {
    expect(repository.match(/useMessagesStore\(\)\.add/g)?.length).toBeGreaterThan(0)
    expect(repository).toContain('REPOSITORY_GRANTS_MESSAGE_IDENTITY')
    expect(repository).not.toContain("'repository-grants:")
    expect(repository).not.toContain('`repository-grants:')
  })

  it('keeps remote consent identities in the constants module', () => {
    expect(remoteWorkers.match(/useMessagesStore\(\)\.add/g)?.length).toBeGreaterThan(0)
    expect(remoteWorkers).toContain('REMOTE_CONSENT_GRANTS_MESSAGE_IDENTITY')
    expect(remoteWorkers).toContain('REMOTE_CONSENT_MESSAGE_IDENTITY')
    expect(remoteWorkers).not.toContain("'remote-consent-grants:")
    expect(remoteWorkers).not.toContain('`remote-consent-grants:')
    expect(remoteWorkers).not.toContain("'remote-consent:")
    expect(remoteWorkers).not.toContain('`remote-consent:')
  })
})
