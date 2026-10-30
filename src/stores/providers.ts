import { isCredentialPending } from '@/utils/transientErrors'
import { defineStore } from 'pinia'
import { writeText } from '@tauri-apps/plugin-clipboard-manager'
import { isTauri } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { retryCredentialStore } from '@/api/credentialStore'

import { invalidateProviderMapping } from '@/composables/providerRepositoryMappingCache'
import { errorMessage, ipcErrorCode, isNonFailureOperation, isTransientBusy, retryTransientRead } from '@/utils/ipcError'
import {
  CREDENTIAL_STORE_CAUSE_KEY_PREFIX, CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_DENIED_CODE, CREDENTIAL_STORE_LOCKED_CODE,
  CREDENTIAL_STORE_SERVICE_MISSING_CODE, CREDENTIAL_STORE_UNAVAILABLE_CODE,
  CREDENTIAL_STORE_UNKNOWN_CODE, CREDENTIAL_STORE_UNRECOGNISED_CODE,
  CREDENTIAL_WARNING_EVENT, CREDENTIAL_WARNING_KEY, CREDENTIAL_WARNING_LISTENER_KEY, CREDENTIAL_WARNING_MAX_LENGTH,
  CREDENTIAL_FOCUS_RETRY_FAILURE_KEY,
} from '@/constants/credentialStore'
import { PULL_REQUEST_ERROR_TOAST_KEYS } from '@/constants/pullRequestErrors'
import {
  PROVIDER_ACCOUNT_LOAD_TOAST_KEY, PROVIDER_CAPABILITY_LABELS, PROVIDER_COPY, PROVIDER_SIGN_IN_ACTIVE, PROVIDER_SIGN_IN_POLL,
  PROVIDER_SIGN_IN_CODE_COPY_TASK_KEY,
} from '@/constants/providers'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { BACKGROUND_TASK_COPY } from '@/constants/backgroundTasks'
import { useShellStore } from '@/stores/shell'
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
  accountRestorationRevision: number
  publishedCredentialCauseMembers: Partial<Record<CredentialCauseKind, string>>
  unavailable: ProviderAccountUnavailable[]
  error: string | null
  accountLoadDetails: string | null
  accountLoadCode: string | null
  busy: boolean
  connecting: boolean
  availability: ProviderOAuthAvailability | null
  signIn: ProviderSignInStatus | null
  signInScope: ProviderScopeProfile | null
  signInGeneration: number
  signInStarting: number | null
  signInCancelling: boolean
}

type AccountState =
  | { kind: 'available'; account: ProviderAccountView }
  | { kind: 'credentialPending'; account: ProviderAccountUnavailable }
  | { kind: 'credentialLocked'; account: ProviderAccountUnavailable }
  | { kind: 'credentialDenied'; account: ProviderAccountUnavailable }
  | { kind: 'credentialServiceMissing'; account: ProviderAccountUnavailable }
  | { kind: 'credentialUnrecognised'; account: ProviderAccountUnavailable }
  | { kind: 'unavailable'; account: ProviderAccountUnavailable; code: string }

const CREDENTIAL_CAUSES = {
  credentialLocked: { code: CREDENTIAL_STORE_LOCKED_CODE, text: CREDENTIAL_STORE_COPY.locked, label: PROVIDER_COPY.retryAccounts },
  credentialDenied: { code: CREDENTIAL_STORE_DENIED_CODE, text: CREDENTIAL_STORE_COPY.denied, label: PROVIDER_COPY.retryAccounts },
  credentialServiceMissing: { code: CREDENTIAL_STORE_SERVICE_MISSING_CODE, text: CREDENTIAL_STORE_COPY.serviceMissing,
    label: CREDENTIAL_STORE_COPY.reconnect },
  credentialUnrecognised: { code: CREDENTIAL_STORE_UNRECOGNISED_CODE, text: CREDENTIAL_STORE_COPY.unrecognised,
    label: PROVIDER_COPY.retryAccounts },
} as const

type CredentialCauseKind = keyof typeof CREDENTIAL_CAUSES
type CredentialCauseState = Extract<AccountState, { kind: CredentialCauseKind }>

const CREDENTIAL_CAUSE_KINDS = Object.keys(CREDENTIAL_CAUSES) as CredentialCauseKind[]

function isCredentialCauseState(state: AccountState): state is CredentialCauseState {
  return (CREDENTIAL_CAUSE_KINDS as string[]).includes(state.kind)
}

function credentialCauseKey(kind: CredentialCauseKind): string {
  return `${CREDENTIAL_STORE_CAUSE_KEY_PREFIX}${kind}`
}

type ProviderFailureOperation = 'connect' | 'sign-in' | 'sign-in-poll' | 'sign-in-cancel' | 'disconnect'

export function issueOpenFailureKey(scope: string, issueId: string | number): string {
  return JSON.stringify(['repository-issue-open', scope, issueId])
}

export function startPullRequestFailureKey(repoPath: string | null, subject: string | null): string {
  return JSON.stringify(['start-pull-request', repoPath, subject])
}

function accountFailureKey(operation: ProviderFailureOperation, subject: string): string {
  return JSON.stringify(['provider-account', operation, subject])
}

function unavailableAccountState(account: ProviderAccountUnavailable): AccountState {
  if (account.errorCode === CREDENTIAL_STORE_UNAVAILABLE_CODE) {
    if (account.credentialStoreReason === 'promptPending') return { kind: 'credentialPending', account }
    if (account.credentialStoreReason === 'locked') return { kind: 'credentialLocked', account }
    if (account.credentialStoreReason === 'denied') return { kind: 'credentialDenied', account }
    if (account.credentialStoreReason === 'serviceMissing') return { kind: 'credentialServiceMissing', account }
    if (account.credentialStoreReason === 'unrecognised') return { kind: 'credentialUnrecognised', account }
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

function publishStartPullRequestFailure(repoPath: string | null, failure: string, subject: string | null = null): void {
  useMessagesStore().add({ key: startPullRequestFailureKey(repoPath, subject), severity: 'error',
    source: CONTEXT_MENU_COPY.labels.startPullRequest, text: failure })
}

export const useProvidersStore = defineStore('providers', {
  state: (): ProviderState => ({
    accountStates: [], pendingCredentialTasks: {}, accountLoadPendingTask: null,
    accounts: [], accountsLoading: false, accountsLoaded: false, accountLoadGeneration: 0, accountMutationGeneration: 0, accountChangeRevision: 0, accountRestorationRevision: 0,
    publishedCredentialCauseMembers: {},
    unavailable: [], error: null, accountLoadDetails: null, accountLoadCode: null,
    busy: false, connecting: false,
    availability: null, signIn: null, signInScope: null, signInGeneration: 0, signInStarting: null, signInCancelling: false,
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
      if (isCredentialPending(this.accountLoadCode)) {
        this.accountLoadDetails = null
        this.error = null
        if (this.accountLoadPendingTask === null) {
          const id = useBackgroundTasksStore().begin({ kind: 'credential-approval', phase: 'queued', identityKey: PROVIDER_ACCOUNT_LOAD_TOAST_KEY })
          useBackgroundTasksStore().reveal(id)
          this.accountLoadPendingTask = id
        }
        return
      }
      if (isNonFailureOperation(reason)) {
        this.accountLoadDetails = null
        this.error = null
        return
      }
      this.clearAccountLoadApproval()
      const message = PROVIDER_COPY.operationFailed
      this.accountLoadDetails = errorMessage(reason, message)
      this.error = message
      useMessagesStore().add({ key: PROVIDER_ACCOUNT_LOAD_TOAST_KEY, severity: 'error',
        failure: { kind: 'provider-account', code: this.accountLoadCode ?? undefined },
        source: PROVIDER_COPY.operationFailedTitle, text: message, detail: this.accountLoadDetails,
        action: { label: PROVIDER_COPY.retryAccounts, identity: PROVIDER_ACCOUNT_LOAD_TOAST_KEY,
          run: () => this.loadAccounts() } }, { toast: false, exhaustedTransient: true })
    },
    async copySignInCode(code: string, isCurrent: () => boolean): Promise<boolean> {
      try {
        await writeText(code)
        if (isCurrent()) useBackgroundTasksStore().resolveFailure({ kind: 'component-progress', repoPath: null,
          subject: PROVIDER_COPY.signInTitle, identityKey: PROVIDER_SIGN_IN_CODE_COPY_TASK_KEY })
        return isCurrent()
      } catch {
        if (isCurrent()) useBackgroundTasksStore().recordFailure({ kind: 'component-progress',
          subject: PROVIDER_COPY.signInTitle, identityKey: PROVIDER_SIGN_IN_CODE_COPY_TASK_KEY },
          PROVIDER_COPY.signInCopyFailed, null)
        return false
      }
    },
    async retryWaitingAccounts(activeReloads: () => readonly (() => void | Promise<void>)[]): Promise<void> {
      try {
        await retryCredentialStore(async () => {
          await this.loadAccounts()
          await Promise.all(activeReloads().map(reload => reload()))
          useMessagesStore().dismissKey(CREDENTIAL_FOCUS_RETRY_FAILURE_KEY)
        })
      } catch (reason: unknown) {
        if (isNonFailureOperation(reason) || isTransientBusy(reason)) return
        useMessagesStore().add({ key: CREDENTIAL_FOCUS_RETRY_FAILURE_KEY,
          failure: { kind: 'provider-account', code: CREDENTIAL_STORE_UNAVAILABLE_CODE },
          severity: 'error', source: CREDENTIAL_STORE_COPY.retryAccounts,
          text: errorMessage(reason, CREDENTIAL_STORE_COPY.unavailable) })
      }
    },
    async subscribeCredentialWarnings(isActive: () => boolean): Promise<() => void> {
      if (!isTauri()) return () => {}
      try {
        const stop = await getCurrentWindow().listen<unknown>(CREDENTIAL_WARNING_EVENT, event => {
          if (!isActive() || typeof event.payload !== 'string' || event.payload.length === 0) return
          useMessagesStore().add({ key: CREDENTIAL_WARNING_KEY, severity: 'warning',
            source: CREDENTIAL_STORE_COPY.warningSource,
            text: event.payload.slice(0, CREDENTIAL_WARNING_MAX_LENGTH) })
        })
        if (isActive()) useMessagesStore().dismissKey(CREDENTIAL_WARNING_LISTENER_KEY)
        return stop
      } catch {
        if (isActive()) useMessagesStore().add({ key: CREDENTIAL_WARNING_LISTENER_KEY, severity: 'warning',
          source: CREDENTIAL_STORE_COPY.warningSource, text: CREDENTIAL_STORE_COPY.warningUnavailable })
        return () => {}
      }
    },
    publishAccountFailure(operation: ProviderFailureOperation, subject: string, message: string,
      retry?: () => Promise<void>, label: string = BACKGROUND_TASK_COPY.retry): void {
      this.error = message
      useMessagesStore().add({ key: accountFailureKey(operation, subject), severity: 'error',
        source: PROVIDER_COPY.operationFailedTitle, text: message,
        action: retry === undefined ? undefined : { label,
          identity: accountFailureKey(operation, subject), run: retry } })
    },
    async startPullRequestInBrowser(candidate: ResolveRemoteBranchReviewRequest | null, isCurrent: () => boolean,
      repoPath: string | null = null) {
      if (candidate === null) {
        publishStartPullRequestFailure(repoPath, CONTEXT_MENU_COPY.unavailable.staleRemoteBranch)
        return null
      }
      const subject = JSON.stringify([candidate.remoteRefName, candidate.expectedOid])
      try {
        const result = await commands.startPullRequestInBrowser(candidate)
        if (isCurrent() && result.status === 'error') publishStartPullRequestFailure(candidate.repoPath, result.error.message, subject)
        return result
      } catch (reason: unknown) {
        if (isCurrent()) publishStartPullRequestFailure(candidate.repoPath,
          reason instanceof Error && reason.message.length > 0 ? reason.message : CONTEXT_MENU_COPY.unavailable.startPrCheckFailed, subject)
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
    publishCredentialCauseGroups(): void {
      const messages = useMessagesStore()
      for (const kind of CREDENTIAL_CAUSE_KINDS) {
        const key = credentialCauseKey(kind)
        const members = this.accountStates.filter(isCredentialCauseState).filter(state => state.kind === kind)
          .map(state => state.account.connectionId).sort()
        if (members.length === 0) {
          delete this.publishedCredentialCauseMembers[kind]
          messages.dismissKey(key)
          useToastStore().remove(key)
          continue
        }
        const signature = JSON.stringify(members)
        if (this.publishedCredentialCauseMembers[kind] === signature) continue
        this.publishedCredentialCauseMembers[kind] = signature
        messages.dismissKey(key)
        const cause = CREDENTIAL_CAUSES[kind]
        messages.add({
          key,
          identity: { kind: 'provider-account', subject: key },
          failure: { kind: 'provider-account', code: cause.code },
          severity: 'error', source: PROVIDER_COPY.operationFailedTitle, text: cause.text,
          detail: `${CREDENTIAL_STORE_COPY.affectedAccounts}${members.join(', ')}`,
          action: { label: cause.label, identity: key, run: () => retryCredentialStore(() => this.loadAccounts()) },
        }, { replace: true })
      }
    },
    transitionAccount(connectionId: string, next: AccountState | null, publishGroups = true): void {
      const messages = useMessagesStore()
      const tasks = useBackgroundTasksStore()
      const key = accountMessageKey(connectionId)
      const pendingTask = this.pendingCredentialTasks[connectionId]
      if (pendingTask !== undefined && next?.kind !== 'credentialPending') {
        tasks.abandon(pendingTask)
        delete this.pendingCredentialTasks[connectionId]
      }
      if (next?.kind === 'available') {
        messages.dismissIdentity({ kind: 'provider-account', subject: connectionId },
          { kind: 'provider-account', provider: connectionId })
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
      if (next !== null && isCredentialCauseState(next)) messages.dismissKey(key)
      if (next?.kind === 'unavailable') {
        const { code, account } = next
        const retryCredentials = code === CREDENTIAL_STORE_UNAVAILABLE_CODE
        messages.add({
          key,
          identity: { kind: 'provider-account', subject: connectionId },
          failure: { kind: 'provider-account', provider: connectionId,
            code: retryCredentials ? CREDENTIAL_STORE_UNKNOWN_CODE : code },
          severity: 'error', source: PROVIDER_COPY.operationFailedTitle, text: PROVIDER_COPY.operationFailed,
          detail: account.detail,
          action: { label: PROVIDER_COPY.retryAccounts, identity: key,
            run: () => retryCredentials ? retryCredentialStore(() => this.loadAccounts()) : this.loadAccounts() },
        }, { replace: true })
      }
      if (publishGroups) this.publishCredentialCauseGroups()
    },
    async loadAccounts(): Promise<void> {
      const request = ++this.accountLoadGeneration
      this.accountsLoading = true
      this.accountLoadDetails = null
      this.accountLoadCode = null
      try {
        const result = await retryTransientRead(() => commands.listProviderAccounts(),
          { wait: () => request === this.accountLoadGeneration })
        if (request !== this.accountLoadGeneration) return
        if (result.status === 'error') {
          this.reportAccountLoadFailure(result.error)
          return
        }
        this.clearAccountLoadApproval()
        const previousAccountViews = [...this.accounts]
        const previousAccounts = JSON.stringify(this.accounts)
        const hadLoadedAccounts = this.accountsLoaded
        const listedIds = new Set([...result.data.accounts, ...result.data.unavailable].map(account => account.connectionId))
        const previousIds = new Set([...this.accountStates.map(state => state.account.connectionId),
          ...this.accounts.map(account => account.connectionId), ...this.unavailable.map(account => account.connectionId)])
        for (const connectionId of previousIds) {
          if (!listedIds.has(connectionId)) this.transitionAccount(connectionId, null, false)
        }
        for (const account of result.data.accounts) this.transitionAccount(account.connectionId, { kind: 'available', account }, false)
        for (const account of result.data.unavailable) this.transitionAccount(account.connectionId, unavailableAccountState(account), false)
        this.publishCredentialCauseGroups()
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
        for (const account of previousAccountViews) {
          const next = result.data.accounts.find(candidate => candidate.connectionId === account.connectionId)
          for (const capability of account.compatibility?.unavailableCapabilities ?? []) {
            if (next?.compatibility?.unavailableCapabilities?.includes(capability) !== true) useMessagesStore().dismissIdentity({
              kind: 'provider-account', subject: `${account.connectionId}:capability:${capability}`,
            })
          }
          if (account.kind === 'gitLab' && next?.kind !== 'gitLab') useMessagesStore().dismissIdentity({
            kind: 'provider-account', subject: `${account.connectionId}:gitlab-verdict`,
          })
        }
        if (hadLoadedAccounts && previousAccounts !== JSON.stringify(this.accounts)) invalidateProviderMapping()
        this.accountsLoaded = true
        this.accountLoadDetails = null
        this.accountLoadCode = null
        this.error = null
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
      return retryTransientRead(() => commands.getProviderIssue(repository, issueNumber))
    },
    async getReference(repository: ProviderRepository, number: number, mergeRequest: boolean) {
      return retryTransientRead(() => commands.getProviderReference(repository, number, mergeRequest))
    },
    async connect(request: ProviderConnectRequest): Promise<boolean> {
      if (this.connecting || this.signingIn) return false
      const subject = JSON.stringify([request.kind, request.apiOrigin, request.webOrigin])
      ++this.accountLoadGeneration
      const generation = ++this.accountMutationGeneration
      this.accountsLoading = false
      this.connecting = true
      this.error = null
      try {
        const result = await retryTransientRead(() => commands.connectProvider(request))
        if (generation !== this.accountMutationGeneration) {
          if (result.status === 'ok') await this.loadAccounts()
          return result.status === 'ok'
        }
        if (result.status === 'error') {
          this.publishAccountFailure('connect', subject, result.error.message,
            async () => { useShellStore().openSettings('accounts') }, PROVIDER_COPY.manageAccounts)
          return false
        }
        ++this.accountLoadGeneration
        this.transitionAccount(result.data.connectionId, { kind: 'available', account: result.data })
        useMessagesStore().dismissKey(accountFailureKey('connect', subject))
        this.accountChangeRevision += 1
        invalidateProviderMapping()
        return true
      } catch {
        if (generation === this.accountMutationGeneration) this.publishAccountFailure('connect', subject,
          PROVIDER_COPY.connectFailed, async () => { useShellStore().openSettings('accounts') }, PROVIDER_COPY.manageAccounts)
        return false
      }
      finally { this.connecting = false }
    },
    async loadOAuthAvailability(): Promise<void> {
      try {
        const result = await retryTransientRead(() => commands.getProviderOauthAvailability())
        if (result.status === 'error') {
          this.error = result.error.message
          useMessagesStore().add({ key: 'provider-account:oauth-availability',
            identity: { kind: 'provider-account', subject: 'oauth-availability' },
            severity: 'error', source: PROVIDER_COPY.signInTitle,
            text: result.error.message,
            action: { label: BACKGROUND_TASK_COPY.retry, identity: 'provider-account:oauth-availability',
              run: () => this.loadOAuthAvailability() } })
          return
        }
        const previousProviders = this.availability?.providers ?? []
        this.availability = result.data
        this.error = null
        useMessagesStore().dismissIdentity({ kind: 'provider-account', subject: 'oauth-availability' })
        for (const provider of result.data.providers) if (provider.configurationError !== null) useMessagesStore().add({
          key: `provider-account:oauth-availability:${provider.kind}`,
          identity: { kind: 'provider-account', subject: `oauth-availability:${provider.kind}` },
          severity: 'warning', source: PROVIDER_COPY.signInTitle,
          text: provider.configurationError,
        })
        for (const provider of result.data.providers) if (provider.configurationError === null) useMessagesStore().dismissIdentity({
          kind: 'provider-account', subject: `oauth-availability:${provider.kind}`,
        })
        for (const provider of previousProviders) if (!result.data.providers.some(candidate => candidate.kind === provider.kind)) {
          useMessagesStore().dismissIdentity({ kind: 'provider-account', subject: `oauth-availability:${provider.kind}` })
        }
      } catch (reason: unknown) {
        this.error = errorMessage(reason, PROVIDER_COPY.operationFailed)
        useMessagesStore().add({ key: 'provider-account:oauth-availability',
          identity: { kind: 'provider-account', subject: 'oauth-availability' },
          severity: 'error', source: PROVIDER_COPY.signInTitle, text: this.error,
          action: { label: BACKGROUND_TASK_COPY.retry, identity: 'provider-account:oauth-availability',
            run: () => this.loadOAuthAvailability() } })
      }
    },
    async startSignIn(kind: ProviderKind, scopeProfile: ProviderScopeProfile): Promise<void> {
      if (this.signingIn || this.connecting) return
      const subject = JSON.stringify([kind, scopeProfile])
      const generation = ++this.signInGeneration
      this.signInScope = scopeProfile
      this.signInStarting = generation
      this.error = null
      const previousAttempt = this.signIn?.attemptId
      this.signIn = null
      if (previousAttempt !== undefined) useMessagesStore().dismissKey(accountFailureKey('sign-in-poll', previousAttempt))
      try {
        const result = await retryTransientRead(() => commands.beginProviderSignIn({ kind, scopeProfile }))
        if (generation !== this.signInGeneration) {
          if (this.signInStarting === generation) this.signInStarting = null
          if (result.status === 'ok') await this.cancelAttempt(result.data)
          return
        }
        if (result.status === 'error') {
          this.publishAccountFailure('sign-in', subject, result.error.message, () => this.startSignIn(kind, scopeProfile))
          return
        }
        this.signIn = result.data
        useMessagesStore().dismissKey(accountFailureKey('sign-in', subject))
        if (this.signInStarting === generation) this.signInStarting = null
        await this.followSignIn(generation, result.data.attemptId)
      } catch (reason: unknown) {
        if (generation === this.signInGeneration) this.publishAccountFailure('sign-in', subject,
          errorMessage(reason, PROVIDER_COPY.operationFailed), () => this.startSignIn(kind, scopeProfile))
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
            const scope = this.signInScope
            if (current.failure !== null) this.publishAccountFailure('sign-in-poll', attemptId, current.failure.message,
              scope === null ? undefined : () => this.startSignIn(current.kind, scope))
            return
          }
          await pause(pollDelay(current))
          if (generation !== this.signInGeneration) return
          const result = await retryTransientRead(() => commands.pollProviderSignIn(attemptId))
          if (generation !== this.signInGeneration) return
          if (result.status === 'error') {
            this.publishAccountFailure('sign-in-poll', attemptId, result.error.message,
              () => this.followSignIn(generation, attemptId))
            return
          }
          if (result.data.attemptId !== attemptId) {
            this.publishAccountFailure('sign-in-poll', attemptId, PROVIDER_COPY.signInMismatch,
              () => this.followSignIn(generation, attemptId))
            return
          }
          this.signIn = result.data
          useMessagesStore().dismissKey(accountFailureKey('sign-in-poll', attemptId))
        }
      } catch (reason: unknown) {
        if (generation === this.signInGeneration) this.publishAccountFailure('sign-in-poll', attemptId,
          errorMessage(reason, PROVIDER_COPY.operationFailed), () => this.followSignIn(generation, attemptId))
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
        const result = await retryTransientRead(() => commands.cancelProviderSignIn(current.attemptId))
        if (generation !== this.signInGeneration) return
        if (result.status === 'error') {
          this.publishAccountFailure('sign-in-cancel', current.attemptId, result.error.message,
            () => this.cancelAttempt(current))
          return
        }
        if (result.data.attemptId !== current.attemptId) {
          this.publishAccountFailure('sign-in-cancel', current.attemptId, PROVIDER_COPY.signInMismatch,
            () => this.cancelAttempt(current))
          return
        }
        this.signIn = result.data
        useMessagesStore().dismissKey(accountFailureKey('sign-in-cancel', current.attemptId))
        this.signInCancelling = false
        await this.followSignIn(generation, current.attemptId)
      } catch (reason: unknown) {
        if (generation === this.signInGeneration) this.publishAccountFailure('sign-in-cancel', current.attemptId,
          errorMessage(reason, PROVIDER_COPY.operationFailed), () => this.cancelAttempt(current))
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
        const result = await retryTransientRead(() => commands.openProviderSignInVerification(current.attemptId))
        if (result.status === 'error') {
          useMessagesStore().add({ key: `provider-verification:${current.attemptId}`,
            identity: { kind: 'provider-account', subject: `verification:${current.attemptId}` },
            severity: 'error', source: PROVIDER_COPY.signInTitle,
            text: result.error.message,
            action: { label: BACKGROUND_TASK_COPY.retry, identity: `provider-verification:${current.attemptId}`,
              run: () => this.openVerificationPage() } })
          return
        }
        useMessagesStore().dismissKey(`provider-verification:${current.attemptId}`)
      } catch (reason: unknown) {
        useMessagesStore().add({ key: `provider-verification:${current.attemptId}`,
          identity: { kind: 'provider-account', subject: `verification:${current.attemptId}` },
          severity: 'error', source: PROVIDER_COPY.signInTitle,
          text: errorMessage(reason, PROVIDER_COPY.operationFailed),
          action: { label: BACKGROUND_TASK_COPY.retry, identity: `provider-verification:${current.attemptId}`,
            run: () => this.openVerificationPage() } })
      }
    },
    async disconnect(connectionId: string): Promise<void> {
      ++this.accountLoadGeneration
      const mutationGeneration = ++this.accountMutationGeneration
      this.accountsLoading = false
      this.busy = true
      try {
        const result = await retryTransientRead(() => commands.disconnectProvider(connectionId))
        if (result.status === 'error') {
          if (mutationGeneration === this.accountMutationGeneration) await this.loadAccounts()
          this.publishAccountFailure('disconnect', connectionId, result.error.message,
            () => this.disconnect(connectionId))
          return
        }
        if (mutationGeneration !== this.accountMutationGeneration) {
          await this.loadAccounts()
          return
        }
        ++this.accountLoadGeneration
        this.transitionAccount(connectionId, null)
        useMessagesStore().dismissKey(accountFailureKey('disconnect', connectionId))
        this.accountChangeRevision += 1
        invalidateProviderMapping()
      } catch (reason: unknown) {
        if (mutationGeneration === this.accountMutationGeneration) await this.loadAccounts()
        this.publishAccountFailure('disconnect', connectionId,
          errorMessage(reason, PROVIDER_COPY.operationFailed), () => this.disconnect(connectionId))
      }
      finally { this.busy = false }
    },
  },
})
