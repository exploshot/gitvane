import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcPullRequestRow from '@/components/molecules/GcPullRequestRow.vue'
import { LOCAL_PULL_REQUEST_COPY } from '@/constants/localPullRequests'
import { inboxRow } from '@/tests/support/pullRequestInboxFixtures'

const local = { repository_identity: 'repository-1', id: 'local-review-1', title: 'Review local changes',
  state: 'open' as const, base_oid: 'a'.repeat(40), head_oid: 'b'.repeat(40), revision: 0, revision_oid: 'c'.repeat(40) }

describe('GcPullRequestRow', () => {
  it('uses the same clickable row for local and provider pull requests', async () => {
    const localRow = mount(GcPullRequestRow, { props: { local } })
    expect(localRow.get('[data-ui="pr-inbox.local-badge"]').text()).toBe(LOCAL_PULL_REQUEST_COPY.localBadge)
    expect(localRow.find('[data-ui="pr-inbox.repository"]').exists()).toBe(false)
    await localRow.get('[data-ui="pr-inbox.row"]').trigger('click')
    expect(localRow.emitted('open')).toHaveLength(1)

    const providerRow = mount(GcPullRequestRow, { props: { provider: inboxRow(1) } })
    expect(providerRow.find('[data-ui="pr-inbox.repository"]').exists()).toBe(true)
    expect(providerRow.find('[data-ui="pr-inbox.local-badge"]').exists()).toBe(false)
  })
})
