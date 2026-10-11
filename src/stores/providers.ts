import { defineStore } from 'pinia'

import { invalidateProviderMapping } from '@/composables/providerRepositoryMappingCache'
import { errorMessage, ipcErrorCode } from '@/utils/ipcError'
import { CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import {
  PROVIDER_ACCOUNT_LOAD_TOAST_KEY, PROVIDER_CAPABILITY_LABELS, PROVIDER_COPY, PROVIDER_SIGN_IN_ACTIVE, PROVIDER_SIGN_IN_POLL,
} from '@/constants/providers'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { PR_INBOX_COPY } from '@/constants/pullRequestInbox'
import { commands } from '@/api/ipcCommands'
import type {
  ProviderAccountView, ProviderConnectRequest, ProviderAccountUnavailable,
  ProviderKind, ProviderOAuthAvailability, ProviderRepository, ProviderScopeProfile, ProviderSignInState, ProviderSignInStatus,
} from '@/types/generated/bindings'

interface ProviderState {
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

function active(state: ProviderSignInState): boolean {
  return (PROVIDER_SIGN_IN_ACTIVE as readonly string[]).includes(state)
}

function pollDelay(status: ProviderSignInStatus): number {
  const seconds = status.pollIntervalSeconds ?? PROVIDER_SIGN_IN_POLL.defaultSeconds
  const bounded = Math.min(
    Math.max(seconds, PROVIDER_SIGN_IN_POLL.minimumSeconds),
    PROVIDER_SIGN_IN_POLL.maximumSeconds,
  )
  return bounded * 1000
}

function pause(milliseconds: number): Promise<void> {
  return new Promise((resolve) => { setTimeout(resolve, milliseconds) })
}

export const useProvidersStore = defineStore('providers', {
  state: (): ProviderState => ({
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
          this.accountsLoaded = false
          const message = PROVIDER_COPY.operationFailed
          this.accountLoadDetails = result.error.message
          this.accountLoadCode = ipcErrorCode(result.error) ?? null
          this.error = message
          toasts.show({ key: PROVIDER_ACCOUNT_LOAD_TOAST_KEY, kind: 'error', message })
          return
        }
        const previousAccounts = JSON.stringify(this.accounts)
        const hadLoadedAccounts = this.accountsLoaded
        this.accounts = result.data.accounts
        for (const account of result.data.accounts) for (const capability of account.compatibility?.unavailableCapabilities ?? []) useMessagesStore().add({
          key: `provider-account:${account.connectionId}:${capability}`,
          identity: { kind: 'provider-account', subject: `${account.connectionId}:capability:${capability}` },
          severity: 'warning', source: PROVIDER_COPY.operationFailed,
          text: `${PROVIDER_COPY.unavailableCapabilities}${PROVIDER_CAPABILITY_LABELS[capability]}`,
          detail: account.connectionId,
        })
        for (const account of result.data.accounts) if (account.kind === 'gitLab') useMessagesStore().add({
          key: `provider-account:${account.connectionId}:gitlab-verdict`,
          identity: { kind: 'provider-account', subject: `${account.connectionId}:gitlab-verdict` },
          severity: 'warning', source: PR_INBOX_COPY.tabs,
          text: PR_INBOX_COPY.gitLabVerdictUnavailable,
        })
        if (hadLoadedAccounts && previousAccounts !== JSON.stringify(this.accounts)) invalidateProviderMapping()
        this.accountsLoaded = true
        this.unavailable = result.data.unavailable
        for (const account of result.data.unavailable) useMessagesStore().add({
          key: `provider-account:${account.connectionId}`,
          identity: { kind: 'provider-account', subject: account.connectionId },
          failure: { kind: 'provider-account', code: 'errorCode' in account && typeof account.errorCode === 'string' ? account.errorCode : undefined,
            provider: account.connectionId },
          severity: 'warning', source: PROVIDER_COPY.operationFailed,
          text: 'errorCode' in account && account.errorCode === CREDENTIAL_STORE_UNAVAILABLE_CODE
            ? CREDENTIAL_STORE_COPY.unavailable : PROVIDER_COPY.operationFailed, detail: account.detail,
        })
        this.accountLoadDetails = null
        this.accountLoadCode = null
        this.error = null
        toasts.remove(PROVIDER_ACCOUNT_LOAD_TOAST_KEY)
      } catch (reason: unknown) {
        if (request === this.accountLoadGeneration) {
          this.accountsLoaded = false
          const message = PROVIDER_COPY.operationFailed
          this.accountLoadDetails = errorMessage(reason, message)
          this.accountLoadCode = ipcErrorCode(reason) ?? null
          this.error = message
          toasts.show({ key: PROVIDER_ACCOUNT_LOAD_TOAST_KEY, kind: 'error', message })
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
        if (result.status === 'error') { this.error = result.error.message; return false }
        ++this.accountLoadGeneration
        this.unavailable = this.unavailable.filter((entry) => entry.connectionId !== result.data.connectionId)
        this.accounts = [...this.accounts.filter((account) => account.connectionId !== result.data.connectionId), result.data]
        this.accountChangeRevision += 1
        invalidateProviderMapping()
        return true
      } catch {
        if (generation === this.accountMutationGeneration) this.error = PROVIDER_COPY.connectFailed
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
            text: result.error.message, detail: result.error.detail ?? undefined })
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
        if (result.status === 'error') { this.error = result.error.message; return }
        this.signIn = result.data
        if (this.signInStarting === generation) this.signInStarting = null
        await this.followSignIn(generation, result.data.attemptId)
      } catch (reason: unknown) {
        if (generation === this.signInGeneration) this.error = errorMessage(reason, PROVIDER_COPY.operationFailed)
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
            if (current.failure !== null) this.error = current.failure.message
            return
          }
          await pause(pollDelay(current))
          if (generation !== this.signInGeneration) return
          const result = await commands.pollProviderSignIn(attemptId)
          if (generation !== this.signInGeneration) return
          if (result.status === 'error') { this.error = result.error.message; return }
          if (result.data.attemptId !== attemptId) { this.error = PROVIDER_COPY.signInMismatch; return }
          this.signIn = result.data
        }
      } catch (reason: unknown) {
        if (generation === this.signInGeneration) this.error = errorMessage(reason, PROVIDER_COPY.operationFailed)
      }
    },
    adoptSignedInAccount(account: ProviderAccountView): void {
      this.unavailable = this.unavailable.filter((entry) => entry.connectionId !== account.connectionId)
      this.accounts = [...this.accounts.filter((entry) => entry.connectionId !== account.connectionId), account]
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
        if (result.status === 'error') { this.error = result.error.message; return }
        if (result.data.attemptId !== current.attemptId) { this.error = PROVIDER_COPY.signInMismatch; return }
        this.signIn = result.data
        this.signInCancelling = false
        await this.followSignIn(generation, current.attemptId)
      } catch (reason: unknown) {
        if (generation === this.signInGeneration) this.error = errorMessage(reason, PROVIDER_COPY.operationFailed)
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
            text: result.error.message, detail: result.error.detail ?? undefined })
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
          this.error = result.error.message
          return
        }
        if (mutationGeneration !== this.accountMutationGeneration) {
          await this.loadAccounts()
          return
        }
        ++this.accountLoadGeneration
        this.accounts = this.accounts.filter((account) => account.connectionId !== connectionId)
        this.unavailable = this.unavailable.filter((entry) => entry.connectionId !== connectionId)
        this.accountChangeRevision += 1
        invalidateProviderMapping()
      } catch (reason: unknown) {
        if (mutationGeneration === this.accountMutationGeneration) await this.loadAccounts()
        this.error = errorMessage(reason, PROVIDER_COPY.operationFailed)
      }
      finally { this.busy = false }
    },
  },
})
