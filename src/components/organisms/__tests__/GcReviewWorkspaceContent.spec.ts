import { enableAutoUnmount, shallowMount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'

import GcReviewWorkspaceContent from '@/components/organisms/GcReviewWorkspaceContent.vue'
import { CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { REVIEW_TAB_KIND } from '@/constants/workspace'
import { useProvidersStore } from '@/stores/providers'
import { useReviewAnalysisStore } from '@/stores/reviewAnalysis'
import type { ReviewTabState } from '@/stores/reviewTabs'
import type { ProviderReviewWorkspaceTab } from '@/stores/workspace'
import type { ProviderAccountView, ProviderReviewDetail } from '@/types/generated/bindings'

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
const detail = { request: { baseOid: 'base', headOid: 'head', author: 'reviewer' }, comments: { items: [] } } as ProviderReviewDetail
const record = {
  detail, busy: false, submitting: false, error: null, section: 'files', selectedPath: null,
  filesTruncated: 0, filesAutoPaging: false, filesPageError: null, linkedRepositoryPath: null,
  linkedMergeBaseOid: null, receipt: null,
} as ReviewTabState
const pending = (id: string) => ({ connectionId: id, detail: 'waiting for approval',
  errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE, canDisconnect: true })

enableAutoUnmount(afterEach)
beforeEach(() => { setActivePinia(createPinia()) })

describe('GcReviewWorkspaceContent', () => {
  it('keeps a connected review visible while another account waits for credentials', () => {
    useProvidersStore().unavailable = [pending(otherConnectionId)]
    useReviewAnalysisStore().transient.errorCode = CREDENTIAL_STORE_UNAVAILABLE_CODE
    const wrapper = shallowMount(GcReviewWorkspaceContent, {
      props: {
        tab, providerTab: tab, localTab: null, localReview: null, record, account,
        couplingRepoPath: null, couplingPaths: [], mode: 'files', draftNotice: null,
        draftSavedAt: null, sessionCommentsPending: false, canAnalyze: true, canRecover: false,
        recovering: false, priorityByPath: {}, stackScope: null, selectedAnchor: null,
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
        draftSavedAt: null, sessionCommentsPending: false, canAnalyze: true, canRecover: false,
        recovering: false, priorityByPath: {}, stackScope: null, selectedAnchor: null,
        selectedStackId: null, expansionKeysByStackId: new Map<string, ReadonlySet<string>>(), detailPaneVisible: false,
        detailReviewNodeId: null, dependencyPaneOpen: false, dependencyReturnFocus: null,
        previewOpen: false, previewContext: null, shortcutSheetOpen: false,
      },
    })

    expect(wrapper.find('[data-ui="review.card"]').exists()).toBe(true)
  })
})
