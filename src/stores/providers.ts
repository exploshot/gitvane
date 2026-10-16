import { defineStore } from 'pinia'
import { MILLISECONDS_PER_SECOND } from '@/constants/time'

import { invalidateProviderMapping } from '@/composables/providerRepositoryMappingCache'
import { errorMessage, ipcErrorCode } from '@/utils/ipcError'
import {
  CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_DENIED_CODE, CREDENTIAL_STORE_LOCKED_CODE, CREDENTIAL_STORE_PENDING_CODE,
  CREDENTIAL_STORE_UNAVAILABLE_CODE, CREDENTIAL_STORE_UNKNOWN_CODE,
} from '@/constants/credentialStore'
import { PULL_REQUEST_ERROR_TOAST_KEYS } from '@/constants/pullRequestErrors'
import { prInboxAccountFailureMessageKey, prInboxAccountMessageKey } from '@/constants/pullRequestInboxMessages'
import { PR_INBOX_BUCKETS } from '@/constants/pullRequestInbox'
import {
  PROVIDER_ACCOUNT_LOAD_TOAST_KEY, PROVIDER_CAPABILITY_LABELS, PROVIDER_COPY, PROVIDER_SIGN_IN_ACTIVE, PROVIDER_SIGN_IN_POLL,
} from '@/constants/providers'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { REPOSITORY_ISSUES_COPY, trackerIssueToastKey } from '@/constants/repositoryIssues'
import { commands } from '@/api/ipcCommands'
import { CONTEXT_MENU_COPY } from '@/constants/contextMenu'
import { BRANCH_ACTION_COPY } from '@/constants/branchActions'
import type {
  ProviderAccountView, ProviderConnectRequest, ProviderAccountUnavailable,
  ProviderKind, ProviderOAuthAvailability, ProviderRepository, ProviderScopeProfile, ProviderSignInState, ProviderSignInStatus,
  ResolveRemoteBranchReviewRequest,
  WorkspaceReview,
} from '@/types/generated/bindings'

interface ProviderState {
  accountStates: AccountState[]
  pendingCredentialTasks: Record<string, number>
  accountLoadPendingTask: number | null
  accounts: ProviderAccountView[]
  accountsLoading: boolean
  accountsLoaded: boolean
  accountLoadGeneration: number
  accountMutationGeneration: number
  accountChangeRevision: number
  unavailable: ProviderAccountUnavailable[]
  error: string | null
  accountLoadDetails: string | null
  accountLoadCode: string | null
  busy: boolean
  connecting: boolean
  availability: ProviderOAuthAvailability | null
  signIn: ProviderSignInStatus | null
  signInGeneration: number
  signInStarting: number | null
  signInCancelling: boolean
}

type AccountState =
  | { kind: 'available'; account: ProviderAccountView }
  | { kind: 'credentialPending'; account: ProviderAccountUnavailable }
  | { kind: 'credentialLocked'; account: ProviderAccountUnavailable }
  | { kind: 'credentialDenied'; account: ProviderAccountUnavailable }
  | { kind: 'unavailable'; account: ProviderAccountUnavailable; code: string }

type ProviderFailureOperation = 'connect' | 'sign-in' | 'sign-in-poll' | 'sign-in-cancel' | 'disconnect'

function unavailableAccountState(account: ProviderAccountUnavailable): AccountState {
  if (account.errorCode === CREDENTIAL_STORE_UNAVAILABLE_CODE) {
    if (account.credentialStoreReason === 'promptPending') return { kind: 'credentialPending', account }
    if (account.credentialStoreReason === 'locked') return { kind: 'credentialLocked', account }
    if (account.credentialStoreReason === 'denied') return { kind: 'credentialDenied', account }
  }
  return { kind: 'unavailable', account, code: account.errorCode }
}

function accountMessageKey(connectionId: string): string {
  return `provider-account:${connectionId}`
}

function active(state: ProviderSignInState): boolean {
  return (PROVIDER_SIGN_IN_ACTIVE as readonly string[]).includes(state)
}

function pollDelay(status: ProviderSignInStatus): number {
  const seconds = status.pollIntervalSeconds ?? PROVIDER_SIGN_IN_POLL.defaultSeconds
  const bounded = Math.min(
    Math.max(seconds, PROVIDER_SIGN_IN_POLL.minimumSeconds),
    PROVIDER_SIGN_IN_POLL.maximumSeconds,
  )
  return bounded * MILLISECONDS_PER_SECOND
}

function pause(milliseconds: number): Promise<void> {
  return new Promise((resolve) => { setTimeout(resolve, milliseconds) })
}

export const useProvidersStore = defineStore('providers', {
  state: (): ProviderState => ({
    accountStates: [], pendingCredentialTasks: {}, accountLoadPendingTask: null,
    accounts: [], accountsLoading: false, accountsLoaded: false, accountLoadGeneration: 0, accountMutationGeneration: 0, accountChangeRevision: 0,
    unavailable: [], error: null, accountLoadDetails: null, accountLoadCode: null,
    busy: false, connecting: false,
    availability: null, signIn: null, signInGeneration: 0, signInStarting: null, signInCancelling: false,
  }),
  getters: {
    signingIn(state): boolean {
      return state.signInStarting !== null || state.signInCancelling || (state.signIn !== null && active(state.signIn.state))
    },
    signInConfigured(state) {
      return (kind: ProviderKind): boolean =>
        state.availability?.providers.find((entry) => entry.kind === kind)?.configured ?? false
    },
  },
  actions: {
    clearAccountLoadApproval(): void {
      if (this.accountLoadPendingTask === null) return
      useBackgroundTasksStore().abandon(this.accountLoadPendingTask)
      this.accountLoadPendingTask = null
    },
    reportAccountLoadFailure(reason: unknown): void {
      this.accountsLoaded = false
      this.accountLoadCode = ipcErrorCode(reason) ?? null
      if (this.accountLoadCode === CREDENTIAL_STORE_PENDING_CODE) {
        this.accountLoadDetails = null
        this.error = null
        useMessagesStore().dismissKey(PROVIDER_ACCOUNT_LOAD_TOAST_KEY)
        useToastStore().remove(PROVIDER_ACCOUNT_LOAD_TOAST_KEY)
        if (this.accountLoadPendingTask === null) {
          const id = useBackgroundTasksStore().begin({ kind: 'credential-approval', phase: 'queued', identityKey: PROVIDER_ACCOUNT_LOAD_TOAST_KEY })
          useBackgroundTasksStore().reveal(id)
          this.accountLoadPendingTask = id
        }
        return
      }
      this.clearAccountLoadApproval()
      const message = PROVIDER_COPY.operationFailed
      this.accountLoadDetails = errorMessage(reason, message)
      this.error = message
      useMessagesStore().add({ key: PROVIDER_ACCOUNT_LOAD_TOAST_KEY, severity: 'error',
        source: PROVIDER_COPY.operationFailedTitle, text: message, detail: this.accountLoadDetails })
    },
    publishAccountFailure(operation: ProviderFailureOperation, message: string): void {
      this.error = message
      useMessagesStore().add({ key: `provider-account:${operation}`, severity: 'error',
        source: PROVIDER_COPY.operationFailedTitle, text: message })
    },
    reportIssueLoadFailure(path: string, code: string | undefined, detail: string): void {
      useMessagesStore().add({ key: `repository-issues:${path}`,
        failure: { kind: 'issues', repository: path, code }, severity: 'error',
        source: REPOSITORY_ISSUES_COPY.title, text: REPOSITORY_ISSUES_COPY.loadFailed, detail })
    },
    reportTrackerIssueFailure(path: string, connectionId: string, detail: string): void {
      useMessagesStore().add({ key: trackerIssueToastKey(path, connectionId), severity: 'error',
        source: REPOSITORY_ISSUES_COPY.title, text: REPOSITORY_ISSUES_COPY.trackerFailed, detail })
    },
    reportIssueMentionLimit(path: string): void {
      useMessagesStore().add({ key: `repository-issues:mentions:${path}`, severity: 'error',
        source: REPOSITORY_ISSUES_COPY.title, text: REPOSITORY_ISSUES_COPY.loadFailed,
        detail: REPOSITORY_ISSUES_COPY.mentionLimit })
    },
    reportIssueLink(path: string, message: string): void {
      useMessagesStore().add({ key: `repository-issues:link:${path}`,
        identity: { kind: 'repository-provider-link', subject: path }, severity: 'warning',
        source: REPOSITORY_ISSUES_COPY.title, text: message })
    },
    reportIssueBranch(path: string, outcome: 'invalid' | 'failed' | 'created'): void {
      const copy = REPOSITORY_ISSUES_COPY
      useMessagesStore().add({ key: `issue-branch:${path}`, severity: outcome === 'created' ? 'info' : 'error',
        source: copy.title, text: outcome === 'created' ? copy.branchCreated : copy.branchFailed,
        detail: outcome === 'invalid' ? copy.invalidIssueId : undefined })
    },
    reportIssueOpenFailure(): void {
      useMessagesStore().add({ key: 'repository-issue-open', severity: 'error',
        source: REPOSITORY_ISSUES_COPY.title, text: REPOSITORY_ISSUES_COPY.openFailed })
    },
    reportTrackerUnconfigured(path: string): void {
      useMessagesStore().add({ key: `repository-issues:tracker:${path}`,
        identity: { kind: 'repository-provider-link', subject: `${path}:tracker` },
        severity: 'warning', source: REPOSITORY_ISSUES_COPY.title,
        text: REPOSITORY_ISSUES_COPY.trackerUnconfigured })
    },
    reportStartPullRequestFailure(repoPath: string | null, failure: string): void {
      useMessagesStore().add({ key: `${repoPath}:${failure}`, severity: 'error',
        source: CONTEXT_MENU_COPY.labels.startPullRequest, text: failure })
    },
    async startPullRequestInBrowser(candidate: ResolveRemoteBranchReviewRequest, isCurrent: () => boolean) {
      try {
        const result = await commands.startPullRequestInBrowser(candidate)
        if (isCurrent() && result.status === 'error') this.reportStartPullRequestFailure(candidate.repoPath, result.error.message)
        return result
      } catch (reason: unknown) {
        if (isCurrent()) this.reportStartPullRequestFailure(candidate.repoPath,
          reason instanceof Error && reason.message.length > 0 ? reason.message : CONTEXT_MENU_COPY.unavailable.startPrCheckFailed)
        throw reason
      }
    },
    async openRemoteBranchReviewInBrowser(target: WorkspaceReview, isCurrent: () => boolean): Promise<void> {
      try {
        const result = await commands.openChangeRequestInBrowser(target.connectionId, target.remoteId, target.number)
        if (isCurrent() && result.status === 'error') useMessagesStore().add({
          key: `branch-action:review:${target.connectionId}:${target.remoteId}:${target.number}`, severity: 'error',
          source: BRANCH_ACTION_COPY.outcomeTitle, text: result.error.message,
        })
      } catch (reason: unknown) {
        if (isCurrent()) useMessagesStore().add({
          key: `branch-action:review:${target.connectionId}:${target.remoteId}:${target.number}`, severity: 'error',
          source: BRANCH_ACTION_COPY.outcomeTitle, text: errorMessage(reason, BRANCH_ACTION_COPY.failed),
        })
      }
    },
    reportIssueIntakeUnavailable(repoPath: string | null, message: string): void {
      const messages = useMessagesStore()
      if (messages.items.some(item => item.text === message)) return
      messages.add({ key: `repository-issues:state:${repoPath ?? ''}`,
        severity: repoPath === null ? 'warning' : 'error', source: REPOSITORY_ISSUES_COPY.title, text: message })
    },
    transitionAccount(connectionId: string, next: AccountState | null): void {
      const previous = this.accountStates.find(state => state.account.connectionId === connectionId)
      const sameFailure = previous !== undefined && next !== null && next.kind !== 'available' && previous.kind === next.kind
        && (previous.kind !== 'unavailable' || next.kind !== 'unavailable' || previous.code === next.code)
      const messages = useMessagesStore()
      const tasks = useBackgroundTasksStore()
      const key = accountMessageKey(connectionId)
      const pendingTask = this.pendingCredentialTasks[connectionId]
      if (pendingTask !== undefined && next?.kind !== 'credentialPending') {
        tasks.abandon(pendingTask)
        delete this.pendingCredentialTasks[connectionId]
      }
      if (!sameFailure) {
        messages.dismissKey(key)
        useToastStore().remove(key)
        const restoreKey = `${PULL_REQUEST_ERROR_TOAST_KEYS.providerAccountRestore}:${connectionId}`
        messages.dismissKey(restoreKey)
        useToastStore().remove(restoreKey)
      }
      this.accountStates = this.accountStates.filter(state => state.account.connectionId !== connectionId)
      this.accounts = this.accounts.filter(account => account.connectionId !== connectionId)
      this.unavailable = this.unavailable.filter(account => account.connectionId !== connectionId)
      if (next !== null) {
        this.accountStates.push(next)
        if (next.kind === 'available') this.accounts.push(next.account)
        else this.unavailable.push(next.account)
      }
      if (next?.kind === 'credentialPending' && pendingTask === undefined) {
        const id = tasks.begin({ kind: 'credential-approval', phase: 'queued', identityKey: connectionId })
        tasks.reveal(id)
        this.pendingCredentialTasks[connectionId] = id
      }
      if (next !== null && next.kind !== 'available' && next.kind !== 'credentialPending') messages.add({
        key,
        identity: { kind: 'provider-account', subject: connectionId },
        failure: { kind: 'provider-account', code: next.kind === 'credentialLocked' ? CREDENTIAL_STORE_LOCKED_CODE
          : next.kind === 'credentialDenied' ? CREDENTIAL_STORE_DENIED_CODE
            : next.code === CREDENTIAL_STORE_UNAVAILABLE_CODE ? CREDENTIAL_STORE_UNKNOWN_CODE : next.code,
          provider: connectionId },
        severity: 'error', source: PROVIDER_COPY.operationFailedTitle,
        text: next.kind === 'credentialLocked' ? CREDENTIAL_STORE_COPY.locked
            : next.kind === 'credentialDenied' ? CREDENTIAL_STORE_COPY.denied : PROVIDER_COPY.operationFailed,
        detail: next.account.detail,
      })
      if (next?.kind === 'credentialPending') {
        for (const bucket of [null, ...PR_INBOX_BUCKETS]) {
          const keys = [prInboxAccountMessageKey(connectionId, bucket),
            prInboxAccountFailureMessageKey(connectionId, bucket)]
          for (const key of keys) {
            messages.dismissKey(key)
            useToastStore().remove(key)
          }
        }
      }
    },
    async loadAccounts(): Promise<void> {
      const request = ++this.accountLoadGeneration
      this.accountsLoading = true
      this.accountLoadDetails = null
      this.accountLoadCode = null
      const toasts = useToastStore()
      try {
        const result = await commands.listProviderAccounts()
        if (request !== this.accountLoadGeneration) return
        if (result.status === 'error') {
          this.reportAccountLoadFailure(result.error)
          return
        }
        this.clearAccountLoadApproval()
        const previousAccounts = JSON.stringify(this.accounts)
        const hadLoadedAccounts = this.accountsLoaded
        const listedIds = new Set([...result.data.accounts, ...result.data.unavailable].map(account => account.connectionId))
        const previousIds = new Set([...this.accountStates.map(state => state.account.connectionId),
          ...this.accounts.map(account => account.connectionId), ...this.unavailable.map(account => account.connectionId)])
        for (const connectionId of previousIds) {
          if (!listedIds.has(connectionId)) this.transitionAccount(connectionId, null)
        }
        for (const account of result.data.accounts) this.transitionAccount(account.connectionId, { kind: 'available', account })
        for (const account of result.data.unavailable) this.transitionAccount(account.connectionId, unavailableAccountState(account))
        for (const account of result.data.accounts) for (const capability of account.compatibility?.unavailableCapabilities ?? []) useMessagesStore().add({
          key: `provider-account:${account.connectionId}:${capability}`,
          identity: { kind: 'provider-account', subject: `${account.connectionId}:capability:${capability}` },
          severity: 'warning', source: PROVIDER_COPY.operationFailedTitle,
          text: `${PROVIDER_COPY.unavailableCapabilities}${PROVIDER_CAPABILITY_LABELS[capability]}`,
          detail: account.connectionId,
        })
        for (const account of result.data.accounts) if (account.kind === 'gitLab') useMessagesStore().add({
          key: `provider-account:${account.connectionId}:gitlab-verdict`,
          identity: { kind: 'provider-account', subject: `${account.connectionId}:gitlab-verdict` },
          severity: 'warning', source: PROVIDER_COPY.gitLabVerdictSource,
          text: PROVIDER_COPY.gitLabVerdictUnavailable,
        })
        if (hadLoadedAccounts && previousAccounts !== JSON.stringify(this.accounts)) invalidateProviderMapping()
        this.accountsLoaded = true
        this.accountLoadDetails = null
        this.accountLoadCode = null
        this.error = null
        toasts.remove(PROVIDER_ACCOUNT_LOAD_TOAST_KEY)
        useMessagesStore().dismissKey(PROVIDER_ACCOUNT_LOAD_TOAST_KEY)
      } catch (reason: unknown) {
        if (request === this.accountLoadGeneration) {
          this.reportAccountLoadFailure(reason)
        }
      } finally {
        if (request === this.accountLoadGeneration) this.accountsLoading = false
      }
    },
    async getIssue(repository: ProviderRepository, issueNumber: number) {
      return commands.getProviderIssue(repository, issueNumber)
    },
    async connect(request: ProviderConnectRequest): Promise<boolean> {
      if (this.connecting || this.signingIn) return false
      ++this.accountLoadGeneration
      const generation = ++this.accountMutationGeneration
      this.accountsLoading = false
      this.connecting = true
      this.error = null
      try {
        const result = await commands.connectProvider(request)
        if (generation !== this.accountMutationGeneration) {
          if (result.status === 'ok') await this.loadAccounts()
          return result.status === 'ok'
        }
        if (result.status === 'error') { this.publishAccountFailure('connect', result.error.message); return false }
        ++this.accountLoadGeneration
        this.transitionAccount(result.data.connectionId, { kind: 'available', account: result.data })
        this.accountChangeRevision += 1
        invalidateProviderMapping()
        return true
      } catch {
        if (generation === this.accountMutationGeneration) this.publishAccountFailure('connect', PROVIDER_COPY.connectFailed)
        return false
      }
      finally { this.connecting = false }
    },
    async loadOAuthAvailability(): Promise<void> {
      try {
        const result = await commands.getProviderOauthAvailability()
        if (result.status === 'error') {
          this.error = result.error.message
          useMessagesStore().add({ key: 'provider-account:oauth-availability',
            identity: { kind: 'provider-account', subject: 'oauth-availability' },
            severity: 'error', source: PROVIDER_COPY.signInTitle,
            text: result.error.message })
          return
        }
        this.availability = result.data
        for (const provider of result.data.providers) if (provider.configurationError !== null) useMessagesStore().add({
          key: `provider-account:oauth-availability:${provider.kind}`,
          identity: { kind: 'provider-account', subject: `oauth-availability:${provider.kind}` },
          severity: 'warning', source: PROVIDER_COPY.signInTitle,
          text: provider.configurationError,
        })
      } catch (reason: unknown) {
        this.error = errorMessage(reason, PROVIDER_COPY.operationFailed)
        useMessagesStore().add({ key: 'provider-account:oauth-availability',
          identity: { kind: 'provider-account', subject: 'oauth-availability' },
          severity: 'error', source: PROVIDER_COPY.signInTitle, text: this.error })
      }
    },
    async startSignIn(kind: ProviderKind, scopeProfile: ProviderScopeProfile): Promise<void> {
      if (this.signingIn || this.connecting) return
      const generation = ++this.signInGeneration
      this.signInStarting = generation
      this.error = null
      this.signIn = null
      try {
        const result = await commands.beginProviderSignIn({ kind, scopeProfile })
        if (generation !== this.signInGeneration) {
          if (this.signInStarting === generation) this.signInStarting = null
          if (result.status === 'ok') await this.cancelAttempt(result.data)
          return
        }
        if (result.status === 'error') { this.publishAccountFailure('sign-in', result.error.message); return }
        this.signIn = result.data
        if (this.signInStarting === generation) this.signInStarting = null
        await this.followSignIn(generation, result.data.attemptId)
      } catch (reason: unknown) {
        if (generation === this.signInGeneration) this.publishAccountFailure('sign-in', errorMessage(reason, PROVIDER_COPY.operationFailed))
      } finally {
        if (this.signInStarting === generation) this.signInStarting = null
      }
    },
    async followSignIn(generation: number, attemptId: string): Promise<void> {
      try {
        while (generation === this.signInGeneration) {
          const current = this.signIn
          if (current === null || current.attemptId !== attemptId) return
          if (current.state === 'connected' && current.account !== null) {
            this.adoptSignedInAccount(current.account)
            return
          }
          if (!active(current.state)) {
            if (current.failure !== null) this.publishAccountFailure('sign-in-poll', current.failure.message)
            return
          }
          await pause(pollDelay(current))
          if (generation !== this.signInGeneration) return
          const result = await commands.pollProviderSignIn(attemptId)
          if (generation !== this.signInGeneration) return
          if (result.status === 'error') { this.publishAccountFailure('sign-in-poll', result.error.message); return }
          if (result.data.attemptId !== attemptId) { this.publishAccountFailure('sign-in-poll', PROVIDER_COPY.signInMismatch); return }
          this.signIn = result.data
        }
      } catch (reason: unknown) {
        if (generation === this.signInGeneration) this.publishAccountFailure('sign-in-poll', errorMessage(reason, PROVIDER_COPY.operationFailed))
      }
    },
    adoptSignedInAccount(account: ProviderAccountView): void {
      this.transitionAccount(account.connectionId, { kind: 'available', account })
      this.accountChangeRevision += 1
      invalidateProviderMapping()
    },
    async cancelAttempt(current: ProviderSignInStatus): Promise<void> {
      const generation = this.signInGeneration
      this.signInCancelling = true
      this.signIn = current
      try {
        const result = await commands.cancelProviderSignIn(current.attemptId)
        if (generation !== this.signInGeneration) return
        if (result.status === 'error') { this.publishAccountFailure('sign-in-cancel', result.error.message); return }
        if (result.data.attemptId !== current.attemptId) { this.publishAccountFailure('sign-in-cancel', PROVIDER_COPY.signInMismatch); return }
        this.signIn = result.data
        this.signInCancelling = false
        await this.followSignIn(generation, current.attemptId)
      } catch (reason: unknown) {
        if (generation === this.signInGeneration) this.publishAccountFailure('sign-in-cancel', errorMessage(reason, PROVIDER_COPY.operationFailed))
      } finally {
        if (generation === this.signInGeneration) this.signInCancelling = false
      }
    },
    async cancelSignIn(): Promise<void> {
      if (this.signInCancelling) return
      const current = this.signIn
      this.signInGeneration++
      if (current === null || !active(current.state)) return
      await this.cancelAttempt(current)
    },
    async openVerificationPage(): Promise<void> {
      const current = this.signIn
      if (current === null) return
      try {
        const result = await commands.openProviderSignInVerification(current.attemptId)
        if (result.status === 'error') {
          useMessagesStore().add({ key: `provider-verification:${current.attemptId}`,
            identity: { kind: 'provider-account', subject: `verification:${current.attemptId}` },
            severity: 'error', source: PROVIDER_COPY.signInTitle,
            text: result.error.message })
          return
        }
      } catch (reason: unknown) {
        useMessagesStore().add({ key: `provider-verification:${current.attemptId}`,
          identity: { kind: 'provider-account', subject: `verification:${current.attemptId}` },
          severity: 'error', source: PROVIDER_COPY.signInTitle,
          text: errorMessage(reason, PROVIDER_COPY.operationFailed) })
      }
    },
    async disconnect(connectionId: string): Promise<void> {
      ++this.accountLoadGeneration
      const mutationGeneration = ++this.accountMutationGeneration
      this.accountsLoading = false
      this.busy = true
      try {
        const result = await commands.disconnectProvider(connectionId)
        if (result.status === 'error') {
          if (mutationGeneration === this.accountMutationGeneration) await this.loadAccounts()
          this.publishAccountFailure('disconnect', result.error.message)
          return
        }
        if (mutationGeneration !== this.accountMutationGeneration) {
          await this.loadAccounts()
          return
        }
        ++this.accountLoadGeneration
        this.transitionAccount(connectionId, null)
        this.accountChangeRevision += 1
        invalidateProviderMapping()
      } catch (reason: unknown) {
        if (mutationGeneration === this.accountMutationGeneration) await this.loadAccounts()
        this.publishAccountFailure('disconnect', errorMessage(reason, PROVIDER_COPY.operationFailed))
      }
      finally { this.busy = false }
    },
  },
})
