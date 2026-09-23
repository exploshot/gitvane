import { shallowMount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import { reactive } from 'vue'

import GcVirtualDiff from '@/components/molecules/GcVirtualDiff.vue'
import GcLocalReview from '@/components/organisms/GcLocalReview.vue'
import { LOCAL_PULL_REQUEST_COPY } from '@/constants/localPullRequests'
import type { LocalReviewState } from '@/stores/localPullRequests'
import { diffFile } from '@/components/molecules/__tests__/diffFixtures'

const LOCAL_REVIEW_SECTION_POPULATION_FLOOR = 2
const LOCAL_REVIEW_FILE_POPULATION_FLOOR = 1
const review: LocalReviewState = {
  identity: { repoPath: '/work/repository', localPullRequestId: 'local-review-1' },
  record: {
    repository_identity: 'repository-1',
    id: 'local-review-1',
    title: 'Review local work',
    state: 'open',
    base_oid: 'a'.repeat(40),
    head_oid: 'b'.repeat(40),
    revision: 0,
    revision_oid: 'c'.repeat(40),
  },
  files: [diffFile],
  loading: false,
  error: null,
  section: 'files',
  selectedPath: diffFile.newPath,
  generation: 1,
}

describe('GcLocalReview', () => {
  it('renders the IPC diff through the shared virtual diff component', () => {
    const wrapper = shallowMount(GcLocalReview, { props: { review: { ...review } } })
    expect(review.files.length).toBeGreaterThanOrEqual(LOCAL_REVIEW_FILE_POPULATION_FLOOR)
    expect(wrapper.getComponent(GcVirtualDiff).props('hunks')).toEqual(diffFile.hunks)
  })

  it('keeps every section tabbable and names the unavailable integrations', async () => {
    const activeReview = reactive({ ...review })
    const wrapper = shallowMount(GcLocalReview, { props: { review: activeReview } })
    const sections = wrapper.findAll('nav button')
    expect(sections.length).toBeGreaterThanOrEqual(LOCAL_REVIEW_SECTION_POPULATION_FLOOR)
    expect(sections).toHaveLength(3)
    const comments = sections[1]
    const checks = sections[2]
    if (comments === undefined || checks === undefined) throw new Error('local review sections are missing')

    await comments.trigger('click')
    expect(wrapper.get('[data-ui="local-review.comments-unavailable"]').text()).toContain(LOCAL_PULL_REQUEST_COPY.commentsUnavailable)
    expect(wrapper.get('[data-ui="local-review.comments-unavailable"]').text()).toContain(LOCAL_PULL_REQUEST_COPY.commentsIntegration)

    await checks.trigger('click')
    expect(wrapper.get('[data-ui="local-review.checks-unavailable"]').text()).toContain(LOCAL_PULL_REQUEST_COPY.checksUnavailable)
    expect(wrapper.get('[data-ui="local-review.checks-unavailable"]').text()).toContain(LOCAL_PULL_REQUEST_COPY.checksIntegration)
  })
})
