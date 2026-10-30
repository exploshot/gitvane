import { enableAutoUnmount, mount, shallowMount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'

import GcReviewWorkspaceContent from '@/components/organisms/GcReviewWorkspaceContent.vue'
import GcReviewHeader from '@/components/organisms/GcReviewHeader.vue'
import GcReviewAnalysisPanel from '@/components/organisms/GcReviewAnalysisPanel.vue'
import GcReviewConstellation from '@/components/organisms/GcReviewConstellation.vue'
import { CREDENTIAL_STORE_PENDING_CODE, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { REVIEW_TAB_COPY } from '@/constants/reviewTabs'
import { REVIEW_TAB_KIND } from '@/constants/workspace'
import { useProvidersStore } from '@/stores/providers'
import { useMessagesStore } from '@/stores/messages'
import { useReviewAnalysisStore } from '@/stores/reviewAnalysis'
import { reviewAnalysis } from '@/tests/support/reviewAnalysisFixtures'
import type { ReviewTabState } from '@/stores/reviewTabs'
import type { ProviderReviewWorkspaceTab } from '@/stores/workspace'
import type { ProviderAccountUnavailable, ProviderAccountView, ProviderReviewDetail } from '@/types/generated/bindings'

const connectionId = 'github|review-account'
const otherConnectionId = 'github|pending-account'
const reviewNumber = 7
const tab: ProviderReviewWorkspaceTab = {
  id: 'review-tab', kind: REVIEW_TAB_KIND, reviewSource: 'provider', repoPath: null,
  review: { connectionId, remoteId: 'repository', fullPath: 'owner/repository', number: reviewNumber },
  localReview: null, label: 'Review', available: true,
}
const account: ProviderAccountView = {
  connectionId, kind: 'gitHub', deployment: 'cloud', accountId: 'review-account', login: 'reviewer',
  apiOrigin: 'https://api.github.com:443', webOrigin: 'https://github.com:443', serverVersion: null,
  providerAccountId: 'provider_account:review',
}
const detail: ProviderReviewDetail = {
  request: { id: 'review-7', number: reviewNumber, title: 'Fixture review', body: '', state: 'open', draft: false,
    author: 'reviewer', sourceBranch: 'feature', targetBranch: 'main', headOid: 'b'.repeat(40),
    baseOid: 'a'.repeat(40), fromFork: false, webUrl: 'https://github.com/owner/repository/pull/7',
    updatedAt: '2026-10-14T12:00:00Z', changedFiles: 0 },
  files: { items: [], nextCursor: null }, comments: { items: [], nextCursor: null },
  checks: { items: [], nextCursor: null, diagnostics: [] },
  statuses: { items: [], nextCursor: null, diagnostics: [] }, actions: [], diagnostics: [],
}
const record = {
  detail, busy: false, submitting: false, error: null, section: 'files', selectedPath: null,
  filesTruncated: 0, filesAutoPaging: false, filesPageError: null, linkedRepositoryPath: null,
  linkedMergeBaseOid: null, receipt: null,
} as ReviewTabState
const pending = (id: string): ProviderAccountUnavailable => ({ connectionId: id, detail: 'waiting for approval',
  errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE, credentialStoreReason: 'promptPending', canDisconnect: true })

enableAutoUnmount(afterEach)
beforeEach(() => { setActivePinia(createPinia()) })

describe('GcReviewWorkspaceContent', () => {
  it.each(['files', 'constellation'] as const)('forwards pending pages in %s mode', mode => {
    const analysis = useReviewAnalysisStore()
    analysis.transient.analysis = reviewAnalysis({
      scope: { providerKind: 'gitHub', providerAccountId: 'account', providerRepositoryId: 'repository',
        pullRequestId: 'review', baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40) },
      intent: 'Review', summary: 'Review', confidence: null,
      stacks: [], files: [], fileTree: [],
    })
    analysis.transient.pageWaiting = { 1: true }
    const wrapper = shallowMount(GcReviewWorkspaceContent, {
      props: {
        tab, providerTab: tab, localTab: null, localReview: null, record, account,
        couplingRepoPath: null, couplingPaths: [], mode, draftNotice: null,
        draftSavedAt: null, sessionCommentsPending: false, canAnalyze: true,
        priorityByPath: {}, stackScope: null, selectedAnchor: null,
        selectedStackId: null, expansionKeysByStackId: new Map<string, ReadonlySet<string>>(), detailPaneVisible: false,
        detailReviewNodeId: null, dependencyPaneOpen: false, dependencyReturnFocus: null,
        previewOpen: false, previewContext: null, shortcutSheetOpen: false,
      },
      global: { stubs: { GcProviderReview: { template: '<div><slot name="constellation" /></div>' } } },
    })
    const child = mode === 'files' ? wrapper.getComponent(GcReviewAnalysisPanel) : wrapper.getComponent(GcReviewConstellation)
    expect(child.props().pageWaiting).toEqual({ 1: true })
    if (mode === 'constellation') expect(wrapper.getComponent(GcReviewConstellation).props('review')).toEqual(tab.review)
  })

  it.each(['files', 'constellation'] as const)('renders no analysis empty state for pending credentials in %s mode', mode => {
    useReviewAnalysisStore().transient.errorCode = CREDENTIAL_STORE_PENDING_CODE
    const wrapper = shallowMount(GcReviewWorkspaceContent, {
      props: {
        tab, providerTab: tab, localTab: null, localReview: null, record, account,
        couplingRepoPath: null, couplingPaths: [], mode, draftNotice: null,
        draftSavedAt: null, sessionCommentsPending: false, canAnalyze: true,
        priorityByPath: {}, stackScope: null, selectedAnchor: null,
        selectedStackId: null, expansionKeysByStackId: new Map<string, ReadonlySet<string>>(), detailPaneVisible: false,
        detailReviewNodeId: null, dependencyPaneOpen: false, dependencyReturnFocus: null,
        previewOpen: false, previewContext: null, shortcutSheetOpen: false,
      },
      global: { stubs: { GcProviderReview: { template: '<div><slot name="constellation" /></div>' } } },
    })
    expect(wrapper.findComponent(GcReviewAnalysisPanel).exists()).toBe(false)
    expect(wrapper.findComponent(GcReviewConstellation).exists()).toBe(false)
  })

  it('shows an empty state with a route back to the inbox when no review is open', async () => {
    const wrapper = mount(GcReviewWorkspaceContent, {
      props: {
        tab: null, providerTab: null, localTab: null, localReview: null, record: null, account: null,
        couplingRepoPath: null, couplingPaths: [], mode: 'files', draftNotice: null,
        draftSavedAt: null, sessionCommentsPending: false, canAnalyze: false,
        priorityByPath: {}, stackScope: null, selectedAnchor: null,
        selectedStackId: null, expansionKeysByStackId: new Map<string, ReadonlySet<string>>(), detailPaneVisible: false,
        detailReviewNodeId: null, dependencyPaneOpen: false, dependencyReturnFocus: null,
        previewOpen: false, previewContext: null, shortcutSheetOpen: false,
      },
    })
    const emptyState = wrapper.get('[data-ui="review.empty"]')
    expect(emptyState.text()).toContain(REVIEW_TAB_COPY.noSelection)
    expect(emptyState.text()).toContain(REVIEW_TAB_COPY.noSelectionDetail)
    await emptyState.get('[data-ui="review.empty-back"]').trigger('click')
    expect(wrapper.emitted('back')).toHaveLength(1)
  })

  it('keeps a connected review visible while another account waits for credentials', () => {
    useProvidersStore().unavailable = [pending(otherConnectionId)]
    useReviewAnalysisStore().transient.errorCode = CREDENTIAL_STORE_UNAVAILABLE_CODE
    const wrapper = shallowMount(GcReviewWorkspaceContent, {
      props: {
        tab, providerTab: tab, localTab: null, localReview: null, record, account,
        couplingRepoPath: null, couplingPaths: [], mode: 'files', draftNotice: null,
        draftSavedAt: null, sessionCommentsPending: false, canAnalyze: true,
        priorityByPath: {}, stackScope: null, selectedAnchor: null,
        selectedStackId: null, expansionKeysByStackId: new Map<string, ReadonlySet<string>>(), detailPaneVisible: false,
        detailReviewNodeId: null, dependencyPaneOpen: false, dependencyReturnFocus: null,
        previewOpen: false, previewContext: null, shortcutSheetOpen: false,
      },
      global: { stubs: { GcProviderReview: { template: '<div data-ui="active-provider-review" />' } } },
    })

    expect(wrapper.find('[data-ui="review.card"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="active-provider-review"]').exists()).toBe(true)
  })

  it('waits when the review account itself has a pending credential', () => {
    useProvidersStore().unavailable = [pending(connectionId)]
    const wrapper = shallowMount(GcReviewWorkspaceContent, {
      props: {
        tab, providerTab: tab, localTab: null, localReview: null, record: null, account: null,
        couplingRepoPath: null, couplingPaths: [], mode: 'files', draftNotice: null,
        draftSavedAt: null, sessionCommentsPending: false, canAnalyze: true,
        priorityByPath: {}, stackScope: null, selectedAnchor: null,
        selectedStackId: null, expansionKeysByStackId: new Map<string, ReadonlySet<string>>(), detailPaneVisible: false,
        detailReviewNodeId: null, dependencyPaneOpen: false, dependencyReturnFocus: null,
        previewOpen: false, previewContext: null, shortcutSheetOpen: false,
      },
    })

    expect(wrapper.find('[data-ui="review.card"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="review.credential-store-unavailable"]').exists()).toBe(false)
  })

  it.each(['locked', 'denied'] as const)('does not show approval waiting for a %s credential', (reason) => {
    useProvidersStore().unavailable = [{ ...pending(connectionId), detail: `credential store ${reason}`, credentialStoreReason: reason }]
    useReviewAnalysisStore().transient.errorCode = CREDENTIAL_STORE_UNAVAILABLE_CODE
    const wrapper = shallowMount(GcReviewWorkspaceContent, {
      props: {
        tab, providerTab: tab, localTab: null, localReview: null, record: null, account: null,
        couplingRepoPath: null, couplingPaths: [], mode: 'files', draftNotice: null,
        draftSavedAt: null, sessionCommentsPending: false, canAnalyze: true,
        priorityByPath: {}, stackScope: null, selectedAnchor: null,
        selectedStackId: null, expansionKeysByStackId: new Map<string, ReadonlySet<string>>(), detailPaneVisible: false,
        detailReviewNodeId: null, dependencyPaneOpen: false, dependencyReturnFocus: null,
        previewOpen: false, previewContext: null, shortcutSheetOpen: false,
      },
    })

    expect(wrapper.find('[data-ui="review.credential-store-unavailable"]').exists()).toBe(false)
  })

  it('keeps cached PR content while credentials wait in Background jobs', () => {
    useProvidersStore().unavailable = [pending(connectionId)]
    const wrapper = shallowMount(GcReviewWorkspaceContent, {
      props: {
        tab, providerTab: tab, localTab: null, localReview: null, record, account: null,
        couplingRepoPath: null, couplingPaths: [], mode: 'files', draftNotice: null,
        draftSavedAt: null, sessionCommentsPending: false, canAnalyze: false,
        priorityByPath: {}, stackScope: null, selectedAnchor: null,
        selectedStackId: null, expansionKeysByStackId: new Map<string, ReadonlySet<string>>(), detailPaneVisible: false,
        detailReviewNodeId: null, dependencyPaneOpen: false, dependencyReturnFocus: null,
        previewOpen: false, previewContext: null, shortcutSheetOpen: false,
      },
      global: { stubs: {
        GcSurface: { template: '<section><slot /></section>' },
        GcProviderReview: { template: '<div data-ui="cached-provider-review" />' },
      } },
    })

    expect(wrapper.find('[data-ui="review.credential-store-unavailable"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="cached-provider-review"]').exists()).toBe(true)
    expect(wrapper.getComponent(GcReviewHeader).props('context')).toEqual(tab.review)
    expect(wrapper.getComponent(GcReviewHeader).props('canAnalyze')).toBe(false)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('renders no inline waiting state before review details load', () => {
    useProvidersStore().unavailable = [pending(connectionId)]
    const wrapper = shallowMount(GcReviewWorkspaceContent, {
      props: {
        tab, providerTab: tab, localTab: null, localReview: null, record: { ...record, detail: null }, account: null,
        couplingRepoPath: null, couplingPaths: [], mode: 'files', draftNotice: null,
        draftSavedAt: null, sessionCommentsPending: false, canAnalyze: false,
        priorityByPath: {}, stackScope: null, selectedAnchor: null,
        selectedStackId: null, expansionKeysByStackId: new Map<string, ReadonlySet<string>>(), detailPaneVisible: false,
        detailReviewNodeId: null, dependencyPaneOpen: false, dependencyReturnFocus: null,
        previewOpen: false, previewContext: null, shortcutSheetOpen: false,
      },
      global: { stubs: { GcSurface: { template: '<section><slot /></section>' } } },
    })

    expect(wrapper.find('[data-ui="review.credential-store-unavailable"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="review.card"]').exists()).toBe(false)
    expect(wrapper.getComponent(GcReviewHeader).props('context')).toEqual(tab.review)
  })

  it('renders no inline retry for a failed review detail load', () => {
    const wrapper = shallowMount(GcReviewWorkspaceContent, {
      props: {
        tab, providerTab: tab, localTab: null, localReview: null,
        record: { ...record, detail: null, error: 'Review unavailable' }, account,
        couplingRepoPath: null, couplingPaths: [], mode: 'files', draftNotice: null,
        draftSavedAt: null, sessionCommentsPending: false, canAnalyze: false,
        priorityByPath: {}, stackScope: null, selectedAnchor: null,
        selectedStackId: null, expansionKeysByStackId: new Map<string, ReadonlySet<string>>(), detailPaneVisible: false,
        detailReviewNodeId: null, dependencyPaneOpen: false, dependencyReturnFocus: null,
        previewOpen: false, previewContext: null, shortcutSheetOpen: false,
      },
    })

    expect(wrapper.text()).not.toContain('Review unavailable')
    expect(wrapper.text()).not.toContain(REVIEW_TAB_COPY.retry)
    expect(wrapper.emitted('load')).toBeUndefined()
  })
})
