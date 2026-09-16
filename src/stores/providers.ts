import { defineStore } from 'pinia'

import {
  PROVIDER_COPY, PROVIDER_PAGE_LIMIT, PROVIDER_SIGN_IN_ACTIVE, PROVIDER_SIGN_IN_POLL,
} from '@/constants/providers'
import { commands } from '@/types/generated/bindings'
import type {
  ProviderAccountView, ProviderConnectRequest, ProviderRepository, ProviderChangeRequest,
  ProviderReviewDetail, ProviderReviewReceipt, ProviderReviewAction, ProviderReviewSection, ProviderAccountUnavailable,
  ProviderKind, ProviderOAuthAvailability, ProviderScopeProfile, ProviderSignInState, ProviderSignInStatus,
} from '@/types/generated/bindings'

interface ProviderState {
  accounts: ProviderAccountView[]
  accountsLoading: boolean
  accountLoadGeneration: number
  unavailable: ProviderAccountUnavailable[]
  accountId: string | null
  repositories: ProviderRepository[]
  repositoryCursor: string | null
  repository: ProviderRepository | null
  requests: ProviderChangeRequest[]
  requestCursor: string | null
  review: ProviderReviewDetail | null
  error: string | null
  busy: boolean
  connecting: boolean
  submitting: boolean
  generation: number
  pages: number
  drafts: Record<string, string>
  action: ProviderReviewAction
  receipt: ProviderReviewReceipt | null
  availability: ProviderOAuthAvailability | null
  signIn: ProviderSignInStatus | null
  signInGeneration: number
  signInStarting: number | null
  signInCancelling: boolean
  verificationOpenError: string | null
}

function message(reason: unknown): string {
  return reason instanceof Error ? reason.message : PROVIDER_COPY.operationFailed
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
    accounts: [], accountsLoading: false, accountLoadGeneration: 0, unavailable: [], accountId: null, repositories: [], repositoryCursor: null,
    repository: null, requests: [], requestCursor: null, review: null, error: null,
    busy: false, connecting: false, submitting: false, generation: 0, pages: 0,
    drafts: {}, action: 'comment', receipt: null,
    availability: null, signIn: null, signInGeneration: 0, signInStarting: null, signInCancelling: false,
    verificationOpenError: null,
  }),
  getters: {
    account(state): ProviderAccountView | null {
      return state.accounts.find((account) => account.connectionId === state.accountId) ?? null
    },
    draftKey(state): string | null {
      if (!state.repository || !state.review) return null
      return JSON.stringify([state.repository.connectionId, state.repository.remoteId, state.review.request.number, state.review.request.headOid])
    },
    draftBody(): string {
      return this.draftKey === null ? '' : this.drafts[this.draftKey] ?? ''
    },
    signingIn(state): boolean {
      return state.signInStarting !== null || state.signInCancelling || (state.signIn !== null && active(state.signIn.state))
    },
    signInConfigured(state) {
      return (kind: ProviderKind): boolean =>
        state.availability?.providers.find((entry) => entry.kind === kind)?.configured ?? false
    },
  },
  actions: {
    setDraft(body: string): void {
      if (this.draftKey !== null) this.drafts[this.draftKey] = body
    },
    resetSelection(): void {
      this.generation++
      this.repository = null
      this.requests = []
      this.requestCursor = null
      this.review = null
      this.receipt = null
      this.error = null
      this.busy = false
      this.pages = 0
    },
    async loadAccounts(): Promise<void> {
      const generation = this.generation
      const request = ++this.accountLoadGeneration
      this.accountsLoading = true
      try {
        const result = await commands.listProviderAccounts()
        if (request !== this.accountLoadGeneration || generation !== this.generation) return
        if (result.status === 'error') { this.error = result.error.message; return }
        this.accounts = result.data.accounts
        this.unavailable = result.data.unavailable
        if (this.accountId !== null && !this.accounts.some((account) => account.connectionId === this.accountId)) {
          this.accountId = null
          this.repositories = []
          this.repositoryCursor = null
          this.resetSelection()
        }
        if (this.accountId === null && this.accounts.length > 0) await this.selectAccount(this.accounts[0].connectionId)
      } catch (reason: unknown) {
        if (request === this.accountLoadGeneration && generation === this.generation) this.error = message(reason)
      } finally {
        if (request === this.accountLoadGeneration) this.accountsLoading = false
      }
    },
    async connect(request: ProviderConnectRequest): Promise<boolean> {
      if (this.connecting || this.signingIn) return false
      this.connecting = true
      this.error = null
      try {
        const result = await commands.connectProvider(request)
        if (result.status === 'error') { this.error = result.error.message; return false }
        this.unavailable = this.unavailable.filter((entry) => entry.connectionId !== result.data.connectionId)
        this.accounts = [...this.accounts.filter((account) => account.connectionId !== result.data.connectionId), result.data]
        await this.selectAccount(result.data.connectionId)
        return true
      } catch { this.error = PROVIDER_COPY.connectFailed; return false }
      finally { this.connecting = false }
    },
    async loadOAuthAvailability(): Promise<void> {
      try {
        const result = await commands.getProviderOauthAvailability()
        if (result.status === 'error') { this.error = result.error.message; return }
        this.availability = result.data
      } catch (reason: unknown) { this.error = message(reason) }
    },
    async startSignIn(kind: ProviderKind, scopeProfile: ProviderScopeProfile): Promise<void> {
      if (this.signingIn || this.connecting) return
      const generation = ++this.signInGeneration
      this.signInStarting = generation
      this.error = null
      this.signIn = null
      this.verificationOpenError = null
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
        if (generation === this.signInGeneration) this.error = message(reason)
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
            await this.adoptSignedInAccount(current.account)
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
        if (generation === this.signInGeneration) this.error = message(reason)
      }
    },
    async adoptSignedInAccount(account: ProviderAccountView): Promise<void> {
      this.unavailable = this.unavailable.filter((entry) => entry.connectionId !== account.connectionId)
      this.accounts = [...this.accounts.filter((entry) => entry.connectionId !== account.connectionId), account]
      await this.selectAccount(account.connectionId)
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
        if (generation === this.signInGeneration) this.error = message(reason)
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
      this.verificationOpenError = null
      try {
        const result = await commands.openProviderSignInVerification(current.attemptId)
        if (result.status === 'error') { this.verificationOpenError = result.error.message; return }
      } catch (reason: unknown) {
        this.verificationOpenError = message(reason)
      }
    },
    async selectAccount(id: string): Promise<void> {
      if (this.submitting) return
      this.resetSelection()
      this.accountId = id
      this.repositories = []
      this.repositoryCursor = null
      await this.loadRepositories()
    },
    async disconnect(connectionId?: string): Promise<void> {
      const id = connectionId ?? this.accountId
      if (id === null || this.submitting) return
      this.busy = true
      try {
        const result = await commands.disconnectProvider(id)
        if (result.status === 'error') {
          await this.loadAccounts()
          this.error = result.error.message
          return
        }
        this.accounts = this.accounts.filter((account) => account.connectionId !== id)
        this.unavailable = this.unavailable.filter((entry) => entry.connectionId !== id)
        for (const key of Object.keys(this.drafts)) {
          const identity: unknown = JSON.parse(key)
          if (Array.isArray(identity) && identity[0] === id) delete this.drafts[key]
        }
        if (this.accountId === id) {
          this.accountId = null
          this.repositories = []
          this.resetSelection()
          if (this.accounts.length > 0) await this.selectAccount(this.accounts[0].connectionId)
        }
      } catch (reason: unknown) {
        await this.loadAccounts()
        this.error = message(reason)
      }
      finally { this.busy = false }
    },
    async loadRepositories(more = false): Promise<void> {
      const id = this.accountId
      if (id === null) return
      const generation = this.generation
      this.busy = true
      try {
        const result = await commands.listProviderRepositories(id, more ? this.repositoryCursor : null)
        if (generation !== this.generation) return
        if (result.status === 'error') { this.error = result.error.message; return }
        this.repositories = more ? [...this.repositories, ...result.data.items] : result.data.items
        this.repositoryCursor = result.data.nextCursor
      } catch (reason: unknown) { if (generation === this.generation) this.error = message(reason) }
      finally { if (generation === this.generation) this.busy = false }
    },
    async mapRepository(fullPath: string): Promise<void> {
      const id = this.accountId
      if (id === null) { this.error = PROVIDER_COPY.missingConnection; return }
      const generation = ++this.generation
      this.busy = true
      this.error = null
      try {
        const result = await commands.mapProviderRepository(id, fullPath)
        if (generation !== this.generation) return
        if (result.status === 'error') { this.error = result.error.message; return }
        await this.selectRepository(result.data)
      } catch (reason: unknown) { if (generation === this.generation) this.error = message(reason) }
      finally { if (generation === this.generation) this.busy = false }
    },
    async selectRepository(repository: ProviderRepository): Promise<void> {
      if (this.submitting) return
      this.resetSelection()
      this.repository = repository
      await this.loadRequests()
    },
    async loadRequests(more = false): Promise<void> {
      const repository = this.repository
      if (repository === null) return
      if (more && this.pages >= PROVIDER_PAGE_LIMIT) { this.error = PROVIDER_COPY.pageLimit; return }
      const generation = this.generation
      this.busy = true
      this.error = null
      try {
        const result = await commands.listProviderChangeRequests(repository, more ? this.requestCursor : null)
        if (generation !== this.generation) return
        if (result.status === 'error') { this.error = result.error.message; return }
        this.requests = more ? [...this.requests, ...result.data.items] : result.data.items
        this.requestCursor = result.data.nextCursor
        this.pages = more ? this.pages + 1 : 1
      } catch (reason: unknown) { if (generation === this.generation) this.error = message(reason) }
      finally { if (generation === this.generation) this.busy = false }
    },
    async loadReview(number: number): Promise<void> {
      const repository = this.repository
      if (repository === null || this.submitting) return
      const generation = ++this.generation
      this.busy = true
      this.error = null
      this.receipt = null
      this.review = null
      this.action = 'comment'
      try {
        const result = await commands.getProviderReview(repository, number)
        if (generation !== this.generation) return
        if (result.status === 'error') { this.error = result.error.message; return }
        this.review = result.data
        this.pages = 1
      } catch (reason: unknown) { if (generation === this.generation) this.error = message(reason) }
      finally { if (generation === this.generation) this.busy = false }
    },
    closeReview(): void {
      if (this.submitting) return
      this.generation++
      this.review = null
      this.receipt = null
      this.busy = false
      this.error = null
    },
    async loadMore(section: ProviderReviewSection): Promise<void> {
      const repository = this.repository
      const review = this.review
      if (repository === null || review === null) return
      const cursor = review[section].nextCursor
      if (cursor === null) return
      if (this.pages >= PROVIDER_PAGE_LIMIT) { this.error = PROVIDER_COPY.pageLimit; return }
      const generation = this.generation
      this.busy = true
      try {
        const result = await commands.loadProviderReviewPage(repository, review.request.number, review.request.headOid, section, cursor)
        if (generation !== this.generation || this.review === null) return
        if (result.status === 'error') { this.error = result.error.message; return }
        const page = result.data
        switch (page.kind) {
          case 'files': this.review.files.items.push(...page.page.items); this.review.files.nextCursor = page.page.nextCursor; break
          case 'comments': this.review.comments.items.push(...page.page.items); this.review.comments.nextCursor = page.page.nextCursor; break
          case 'checks': this.review.checks.items.push(...page.page.items); this.review.checks.nextCursor = page.page.nextCursor; break
          case 'statuses': this.review.statuses.items.push(...page.page.items); this.review.statuses.nextCursor = page.page.nextCursor; break
        }
        this.pages++
      } catch (reason: unknown) { if (generation === this.generation) this.error = message(reason) }
      finally { if (generation === this.generation) this.busy = false }
    },
    async submit(): Promise<void> {
      if (this.submitting || this.repository === null || this.review === null || this.draftKey === null) return
      if (!this.review.actions.includes(this.action)) { this.error = PROVIDER_COPY.reviewUnavailable; return }
      if (this.receipt !== null && !this.receipt.confirmed) return
      const key = this.draftKey
      const generation = this.generation
      this.submitting = true
      this.error = null
      try {
        const result = await commands.submitProviderReview({ repository: this.repository, number: this.review.request.number,
          expectedHead: this.review.request.headOid, action: this.action, body: this.draftBody })
        if (generation !== this.generation) return
        if (result.status === 'error') { this.error = result.error.message; return }
        this.receipt = result.data
        if (result.data.confirmed) delete this.drafts[key]
      } catch (reason: unknown) {
        this.error = message(reason)
        this.receipt = { confirmed: false, receiptId: null, detail: PROVIDER_COPY.uncertain }
      } finally { this.submitting = false }
    },
  },
})
