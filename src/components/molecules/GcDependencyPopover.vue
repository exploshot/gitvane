<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import type { DependencyIdentity, DependencyInsight } from '@/types/generated/bindings'
import type { DependencyPopoverFailure, DependencyPopoverTarget } from '@/composables/useDependencyPopover'
import type { ReviewCanvasRect } from '@/composables/useReviewCanvasViewport'
import { DEPENDENCY_STATUS_CLASSES, DEPENDENCY_STATUS_COPY, DEPENDENCY_INTEGRATION_COPY, DEPENDENCY_DETAIL_COPY } from '@/constants/dependencyInsights'
import { DEPENDENCY_POPOVER, DEPENDENCY_POPOVER_COPY as copy, DEPENDENCY_POPOVER_ICONS } from '@/constants/dependencyPopover'

const props = defineProps<{
  id: string
  target: DependencyPopoverTarget
  loading: boolean
  insight: DependencyInsight | null
  failure?: DependencyPopoverFailure
  pinned: boolean
  visibleRect?: ReviewCanvasRect
}>()
const emit = defineEmits<{
  details: [identity: DependencyIdentity]
  dismiss: []
  close: []
  enter: []
  leave: [event: MouseEvent | FocusEvent]
  element: [element: HTMLElement | null]
}>()
const panel = ref<HTMLElement | null>(null)
const left = ref<number>(DEPENDENCY_POPOVER.margin)
const top = ref<number>(DEPENDENCY_POPOVER.margin)
const width = ref<number>(DEPENDENCY_POPOVER.width)
const maximumHeight = ref(0)
const ready = ref(false)
const status = computed<keyof typeof DEPENDENCY_STATUS_COPY>(() => {
  if (props.loading) return 'loading'
  if (props.failure !== undefined && props.failure !== null) return props.failure
  const value = props.insight
  if (value === null) return 'absent'
  if (value.status !== 'clear') return value.status
  if (value.provenance.freshness !== 'fresh') return value.provenance.freshness
  if (value.resolutionState !== 'resolved' || value.resolved === null) return 'unknown'
  if (value.identity.source !== 'registry') return 'unsupported'
  if (value.findings.some(finding => !finding.withdrawn)) return 'vulnerable'
  return 'clear'
})
const releaseStatus = computed(() => {
  if (props.loading || props.failure || props.insight === null) return copy.releaseUnknown
  switch (props.insight.releases.state) {
    case 'known': return copy.known
    case 'offline': return copy.offline
    case 'unsupported': return copy.unsupported
    case 'unknown': return copy.releaseUnknown
    default: return copy.releaseUnknown
  }
})
const releases = computed(() => !props.loading && !props.failure && props.insight?.releases.state === 'known' ? props.insight.releases : null)
const findings = computed(() => props.loading || props.failure ? [] : props.insight?.findings.slice(0, DEPENDENCY_POPOVER.maxFindings).filter(finding => !finding.withdrawn) ?? [])
const fetchedAt = computed(() => {
  const value = props.insight?.provenance.fetchedAtMillis
  if (value === null || value === undefined || !Number.isSafeInteger(value)) return copy.invalidDate
  const date = new Date(value)
  if (!Number.isFinite(date.getTime())) return copy.invalidDate
  return new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short', timeZone: 'UTC' }).format(date)
})
let positioning = 0
let lastAnchorRect = props.target.anchorRect
async function position(): Promise<void> {
  const run = ++positioning
  width.value = Math.max(0, Math.min(DEPENDENCY_POPOVER.width, window.innerWidth - DEPENDENCY_POPOVER.margin * 2))
  maximumHeight.value = Math.max(0, window.innerHeight - DEPENDENCY_POPOVER.margin * 2)
  await nextTick()
  if (run !== positioning || panel.value === null) return
  const sameAnchor = props.target.anchor.isConnected && props.target.anchor.textContent === props.target.anchorText
  if (!sameAnchor && !props.pinned) { emit('dismiss'); return }
  if (sameAnchor) lastAnchorRect = props.target.anchor.getBoundingClientRect()
  const box = panel.value.getBoundingClientRect()
  left.value = Math.max(DEPENDENCY_POPOVER.margin, Math.min(lastAnchorRect.left, window.innerWidth - box.width - DEPENDENCY_POPOVER.margin))
  const below = lastAnchorRect.bottom + DEPENDENCY_POPOVER.gap
  const desired = below + box.height <= window.innerHeight - DEPENDENCY_POPOVER.margin ? below : lastAnchorRect.top - box.height - DEPENDENCY_POPOVER.gap
  top.value = Math.max(DEPENDENCY_POPOVER.margin, Math.min(desired, window.innerHeight - box.height - DEPENDENCY_POPOVER.margin))
  ready.value = true
}
let resize: ResizeObserver | null = null
watch(panel, element => {
  emit('element', element)
  resize?.disconnect()
  if (element !== null) {
    resize = new ResizeObserver(() => { void position() })
    resize.observe(element)
    resize.observe(props.target.anchor)
    void position()
  }
}, { flush: 'post' })
watch(() => props.target, target => { lastAnchorRect = target.anchorRect; void position() }, { flush: 'post' })
watch(() => [props.insight, props.loading, props.failure, props.pinned, props.visibleRect], () => { void position() }, { flush: 'post', deep: true })
window.addEventListener('resize', position)
window.addEventListener('scroll', position, true)
onBeforeUnmount(() => {
  positioning += 1
  resize?.disconnect()
  window.removeEventListener('resize', position)
  window.removeEventListener('scroll', position, true)
  emit('element', null)
})
</script>

<template>
  <Teleport to="body">
    <section
      :id="id"
      ref="panel"
      role="dialog"
      :aria-label="`${copy.label}: ${target.identity.name}`"
      :aria-busy="loading"
      tabindex="-1"
      data-dependency-popover
      class="rounded-gc-8 border border-bd bg-panel text-gc-12 text-tx shadow-2xl focus-visible:outline focus-visible:outline-ac"
      :style="{ position: 'fixed', zIndex: DEPENDENCY_POPOVER.layer, left: `${left}px`, top: `${top}px`, width: `${width}px`, maxHeight: `${maximumHeight}px`, overflow: 'auto', overflowWrap: 'anywhere', visibility: ready ? 'visible' : 'hidden' }"
      @mouseenter="emit('enter')"
      @focusin="emit('enter')"
      @mouseleave="emit('leave', $event)"
      @focusout="emit('leave', $event)"
    >
      <header class="flex items-center gap-gc-8 border-b border-bd px-gc-14 py-gc-10">
        <div class="min-w-0 flex-1">
          <strong>
            {{ target.identity.name }}
          </strong>
          <p class="text-tx3">
            {{ target.identity.ecosystem }}
          </p>
        </div>
        <span
          v-if="pinned"
          class="text-tx3"
        >
          {{ copy.pinned }}
        </span>
        <button
          type="button"
          :aria-label="copy.close"
          class="rounded-gc-3 px-gc-6 py-gc-4 text-tx3 hover:bg-elev"
          @click="emit('close')"
        >
          <GcIcon name="x" />
        </button>
      </header>
      <div class="space-y-gc-12 p-gc-14">
        <div>
          <h3 class="text-tx3">
            {{ copy.security }}
          </h3>
          <p
            role="status"
            data-security-status
            :data-state="status"
            :class="DEPENDENCY_STATUS_CLASSES[status]"
            class="flex items-center gap-gc-6"
          >
            <GcIcon :name="DEPENDENCY_POPOVER_ICONS[status]" />
            {{ DEPENDENCY_STATUS_COPY[status] }}
          </p>
        </div>
        <dl class="grid grid-cols-2 gap-gc-8">
          <div>
            <dt class="text-tx3">
              {{ copy.declared }}
            </dt>
            <dd>
              {{ insight?.declared.raw ?? copy.unknown }}
            </dd>
          </div>
          <div>
            <dt class="text-tx3">
              {{ copy.resolved }}
            </dt>
            <dd>
              {{ insight?.resolved?.version ?? copy.unknown }}
            </dd>
          </div>
        </dl>
        <dl
          data-dependency-identity
          class="text-tx3"
        >
          <dt>
            {{ DEPENDENCY_DETAIL_COPY.manifest }}
          </dt>
          <dd>
            {{ target.identity.manifestPath }}
          </dd>
          <dt>
            {{ DEPENDENCY_DETAIL_COPY.workspace }}
          </dt>
          <dd>
            {{ target.identity.workspaceRoot || DEPENDENCY_DETAIL_COPY.repositoryRoot }}
          </dd>
          <dt>
            {{ DEPENDENCY_DETAIL_COPY.packageSource }}
          </dt>
          <dd>
            {{ target.identity.source }}
          </dd>
          <template v-if="target.identity.aliasOf !== null">
            <dt>
              {{ DEPENDENCY_DETAIL_COPY.alias }}
            </dt>
            <dd>
              {{ target.identity.aliasOf }}
            </dd>
          </template>
        </dl>
        <div
          data-release-status
          class="space-y-gc-4 text-tx2"
        >
          <h3 class="text-tx3">
            {{ copy.updates }}
          </h3>
          <p class="flex items-center gap-gc-6">
            <GcIcon name="tag" />
            {{ releaseStatus }}
          </p>
          <dl class="grid grid-cols-2 gap-gc-8">
            <div>
              <dt class="text-tx3">
                {{ copy.within }}
              </dt>
              <dd>
                {{ releases?.latestWithinConstraint ?? copy.unknown }}
              </dd>
            </div>
            <div>
              <dt class="text-tx3">
                {{ copy.overall }}
              </dt>
              <dd>
                {{ releases?.latestStableOverall ?? copy.unknown }}
              </dd>
            </div>
          </dl>
          <p v-if="releases?.majorUpgrade">
            {{ copy.major }}
          </p>
        </div>
        <ul
          v-if="findings.length"
          class="space-y-gc-12"
        >
          <li
            v-for="finding in findings"
            :key="finding.identifier.primary"
            class="space-y-gc-4"
          >
            <strong>
              {{ finding.identifier.primary }}
            </strong>
            <p>
              {{ finding.summary }}
            </p>
            <dl>
              <div>
                <dt class="text-tx3">
                  {{ copy.severity }}
                </dt>
                <dd>
                  {{ finding.severity.kind === 'known' ? finding.severity.vector : copy.unknown }}
                </dd>
              </div>
              <div>
                <dt class="text-tx3">
                  {{ copy.fixed }}
                </dt>
                <dd>
                  {{ finding.fixedVersions.length ? finding.fixedVersions.join(', ') : copy.unknown }}
                </dd>
              </div>
              <div>
                <dt class="text-tx3">
                  {{ DEPENDENCY_DETAIL_COPY.affectedVersions }}
                </dt>
                <dd>
                  {{ finding.affectedVersions.join(', ') || copy.unknown }}
                </dd>
              </div>
              <div>
                <dt class="text-tx3">
                  {{ copy.licence }}
                </dt>
                <dd>
                  {{ finding.sourceLicence }}
                </dd>
              </div>
            </dl>
            <p class="text-tx3">
              {{ DEPENDENCY_INTEGRATION_COPY.linkUnavailable }}
            </p>
          </li>
        </ul>
        <dl class="text-tx3">
          <div>
            <dt>
              {{ DEPENDENCY_DETAIL_COPY.revision }}
            </dt>
            <dd data-bundle-revision>
              {{ insight?.provenance.bundleRevisionSha256 ?? copy.unknown }}
            </dd>
          </div>
          <div>
            <dt>
              {{ DEPENDENCY_DETAIL_COPY.freshness }}
            </dt>
            <dd data-bundle-freshness>
              {{ insight ? DEPENDENCY_DETAIL_COPY[insight.provenance.freshness] : copy.unknown }}
            </dd>
          </div>
          <div>
            <dt>
              {{ copy.source }}
            </dt>
            <dd>
              {{ insight ? copy.osv : copy.unknown }}
            </dd>
          </div>
          <div>
            <dt>
              {{ copy.checked }}
            </dt>
            <dd>
              {{ fetchedAt }}
            </dd>
          </div>
        </dl>
        <button
          type="button"
          class="rounded-gc-4 border border-bd px-gc-10 py-gc-6 text-ac2 hover:bg-elev"
          @click="emit('details', { ...target.identity })"
        >
          {{ copy.details }}
        </button>
      </div>
    </section>
  </Teleport>
</template>
