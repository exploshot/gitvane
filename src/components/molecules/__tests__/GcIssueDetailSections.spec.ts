import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, expect, it } from 'vitest'
import { readFileSync } from 'node:fs'
import GcIssueDetailSections from '@/components/molecules/GcIssueDetailSections.vue'
import { REPOSITORY_ISSUES_COPY as labels } from '@/constants/repositoryIssues'
import type { ProviderIssue } from '@/types/generated/bindings'

enableAutoUnmount(afterEach)

const issue: ProviderIssue = {
  number: 973,
  id: '973',
  title: 'Review details',
  author: 'author',
  state: 'open',
  assignee: null,
  assignees: [],
  labels: [],
  source: 'gitHub',
  webUrl: 'https://github.com/example/repo/issues/973',
  updatedAtMillis: null,
  description: null,
  commentCount: 1,
  details: {
    description: '**Description** <script>alert(1)</script>',
    comments: [{ body: 'Reply', author: null, createdAtMillis: 1 }],
    customFields: [{ name: 'Team', values: ['Platform'] }],
    linkedIssues: null,
    linkedPullRequests: [{ source: 'gitHub', id: '42', title: 'Fix review', relationship: 'related', webUrl: null }],
  },
}

const props = {
  issue,
  labels,
  ageLabel: () => 'now',
  sourceLabel: () => 'GitHub',
}

it('renders shared issue detail safely in compact and full layouts', () => {
  const compact = mount(GcIssueDetailSections, { props: { ...props, variant: 'compact' } })
  expect(compact.text()).toContain('Description')
  expect(compact.text()).toContain('Reply')
  expect(compact.text()).toContain('Platform')
  expect(compact.text()).toContain('Fix review')
  expect(compact.find('script').exists()).toBe(false)

  const full = mount(GcIssueDetailSections, { props: { ...props, variant: 'full' } })
  expect(full.text()).toContain(labels.description)
  expect(full.text()).toContain(labels.comments)
  expect(full.text()).toContain(labels.customFields)
  expect(full.text()).toContain(labels.linkedPullRequests)
  expect(full.text()).toContain('GitHub · 42 · Fix review')
  expect(full.find('script').exists()).toBe(false)
})

it('keeps full layout empty states for available but empty details', () => {
  const empty: ProviderIssue = { ...issue, details: {
    description: null,
    comments: [],
    customFields: [],
    linkedIssues: null,
    linkedPullRequests: [],
  } }
  const wrapper = mount(GcIssueDetailSections, { props: { ...props, issue: empty, variant: 'full' } })
  expect(wrapper.text()).toContain(labels.noDescription)
  expect(wrapper.text()).toContain(labels.noComments)
  expect(wrapper.text()).toContain(labels.noCustomFields)
  expect(wrapper.text()).toContain(labels.noLinkedPullRequests)
})

it('scopes intake paragraph and list colours to the full variant', () => {
  const compact = mount(GcIssueDetailSections, { props: { ...props, variant: 'compact' } })
  const compactLabels = compact.findAll('.issue-detail-sections > div > p')
  expect(compactLabels).toHaveLength(4)
  for (const label of compactLabels) expect(label.classes()).toContain('text-tx3')
  expect(compact.find('.issue-detail-sections-full').exists()).toBe(false)

  const full = mount(GcIssueDetailSections, { props: { ...props, variant: 'full' } })
  expect(full.find('.issue-detail-sections-full').exists()).toBe(true)
  const source = readFileSync(new URL('../GcIssueDetailSections.vue', import.meta.url), 'utf8')
  expect(source).toContain('.issue-detail-sections-full p, .issue-detail-sections-full li { color: var(--gc-tx2); }')
  expect(source).not.toContain('.issue-detail-sections p, .issue-detail-sections li { color: var(--gc-tx2); }')
})
