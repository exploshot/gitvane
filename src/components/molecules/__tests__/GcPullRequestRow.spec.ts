import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcPullRequestRow from '@/components/molecules/GcPullRequestRow.vue'
import { LOCAL_PULL_REQUEST_COPY } from '@/constants/localPullRequests'
import { PR_REVIEW_DECISION_COPY } from '@/constants/pullRequestDashboard'
import { inboxRow } from '@/tests/support/pullRequestInboxFixtures'

const local = { repository_identity: 'repository-1', id: 'local-review-1', title: 'Review local changes',
  state: 'open' as const, base_oid: 'a'.repeat(40), head_oid: 'b'.repeat(40), revision: 0, revision_oid: 'c'.repeat(40) }

describe('GcPullRequestRow', () => {
  it('reserves review chips for decisions that distinguish a row', () => {
    const base = inboxRow(1)
    const ready = mount(GcPullRequestRow, { props: { provider: { ...base, pullRequest: { ...base.pullRequest, reviewDecision: 'reviewRequired' } } } })
    expect(ready.find('[data-ui="pr-inbox.review-state"]').exists()).toBe(false)
    const approved = mount(GcPullRequestRow, { props: { provider: { ...base, pullRequest: { ...base.pullRequest, reviewDecision: 'approved' } } } })
    expect(approved.get('[data-ui="pr-inbox.review-state"]').text()).toBe(PR_REVIEW_DECISION_COPY.approved)
  })

  it('uses the same clickable row for local and provider pull requests', async () => {
    const localRow = mount(GcPullRequestRow, { props: { local } })
    expect(localRow.get('[data-ui="pr-inbox.local-badge"]').text()).toBe(LOCAL_PULL_REQUEST_COPY.localBadge)
    expect(localRow.findAll('[data-ui="oid-token.value"]')).toHaveLength(2)
    expect(localRow.find('[data-ui="pr-inbox.repository"]').exists()).toBe(false)
    await localRow.get('[data-ui="pr-inbox.row"]').trigger('click')
    expect(localRow.emitted('open')).toHaveLength(1)

    const providerRow = mount(GcPullRequestRow, { props: { provider: inboxRow(1) } })
    expect(providerRow.find('[data-ui="pr-inbox.repository"]').exists()).toBe(true)
    expect(providerRow.find('[data-ui="pr-inbox.local-badge"]').exists()).toBe(false)
  })
})
