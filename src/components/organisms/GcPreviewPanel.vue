<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import { closePreviewWebview, navigatePreview, nextPreviewWebviewOwner, openPreviewWebview, setPreviewViewport } from '@/api/preview'
import {
  PREVIEW_COPY as copy, PREVIEW_LOG_CHAR_LIMIT, PREVIEW_PANEL_MAX_VIEWPORT_FRACTION,
  PREVIEW_PANEL_MIN_WIDTH_PX, PREVIEW_POLL_MS, PREVIEW_RESIZE_STEP_PX,
  PREVIEW_VIEWPORT_THROTTLE_MS, PREVIEW_TABLET_WIDTH_PX, PREVIEW_MOBILE_WIDTH_PX,
} from '@/constants/preview'
import { usePreviewStore } from '@/stores/preview'
import type { PreviewBounds, PreviewNavigation } from '@/types/generated/bindings'

const props = defineProps<{
  tabId: string
  repositoryPath: string | null
  pullRequestId: string | null
  revision: string
  width: number
}>()
const emit = defineEmits<{ close: []; resize: [width: number] }>()
const store = usePreviewStore()
const state = computed(() => store.records[props.tabId] ?? null)
const session = computed(() => {
  const current = state.value
  return current?.status.kind === 'configured' ? current.status.session : null
})
const editor = computed({
  get: () => state.value?.draftText ?? '',
  set: (value: string) => { store.editDraft(props.tabId, value) },
})
const unsavedDraft = computed(() => {
  const current = state.value
  return current !== null && current.source === 'detected' && current.settings !== null
    && (current.savingDraft || current.status.kind === 'conflict'
      || current.draftRevision !== current.savedDraftRevision
      || current.draftText !== JSON.stringify(current.settings.proposal, null, 2))
})
const exportText = ref<string | null>(null)
const closeButton = ref<InstanceType<typeof GcButton> | null>(null)
const viewport = ref<'desktop' | 'tablet' | 'mobile'>('desktop')
const panel = ref<HTMLElement | null>(null)
const surface = ref<HTMLElement | null>(null)
const browserReady = ref(false)
const browserUnavailable = ref(false)
const webviewOwner = nextPreviewWebviewOwner()
const logs = computed(() => {
  const bytes = session.value?.logs
  if (bytes === undefined) return ''
  return new TextDecoder().decode(new Uint8Array(bytes)).slice(-PREVIEW_LOG_CHAR_LIMIT)
})
const active = computed(() => session.value?.phase === 'running' || session.value?.phase === 'ready')
const endpoint = computed(() => {
  const current = state.value
  const activeSession = session.value
  if (current === null || activeSession === null || !active.value
    || current.revision !== props.revision || activeSession.identity.revision !== props.revision
    || activeSession.connection !== 'connected') return null
  return activeSession.endpoint
})
const stale = computed(() => state.value !== null && state.value.staleRevision !== null && state.value.staleRevision !== props.revision)
const sessionId = computed(() => {
  const activeSession = session.value
  if (endpoint.value === null || activeSession === null) return null
  return JSON.stringify({ identity: activeSession.identity, generation: activeSession.generation })
})
const status = computed(() => {
  const current = state.value
  if (current === null || current.status.kind === 'loading') return ''
  if (current.status.kind === 'conflict') return copy.configurationChanged
  if (current.status.kind === 'unavailable') return copy.unavailableReason(current.status.reason)
  if (current.status.kind === 'rejected') return copy.rejection(current.status.reason)
  if (current.status.kind === 'none') return copy.noConfiguration
  if (session.value?.phase === 'failed') return copy.failure(session.value.failure ?? 'unknown')
  if (session.value?.phase === 'stopped') return copy.stopped
  if (active.value && endpoint.value !== null) return copy.running
  if (active.value) return copy.endpointUnavailable
  if (current.settings === null) return copy.noConfiguration
  if (current.settings.localAuthorization === null) return copy.authorization
  if (!current.settings.proposal.capabilities.browser) return copy.unsupported
  return copy.noSession
})
let poll: ReturnType<typeof setInterval> | undefined
let observer: ResizeObserver | undefined
let viewportTimer: ReturnType<typeof setTimeout> | undefined
let attachedSessionId: string | null = null
let browserEpoch = 0
let waitingForBounds = false
let panelClosing = false
let dragX: number | null = null
let dragWidth = 0

function surfaceBounds(): PreviewBounds | null {
  const rectangle = surface.value?.getBoundingClientRect()
  if (rectangle === undefined || !Number.isFinite(rectangle.left) || !Number.isFinite(rectangle.top)
    || !Number.isFinite(rectangle.width) || !Number.isFinite(rectangle.height)
    || rectangle.width <= 0 || rectangle.height <= 0) return null
  const width = viewport.value === 'mobile' ? Math.min(rectangle.width, PREVIEW_MOBILE_WIDTH_PX)
    : viewport.value === 'tablet' ? Math.min(rectangle.width, PREVIEW_TABLET_WIDTH_PX) : rectangle.width
  return { x: rectangle.left + (rectangle.width - width) / 2, y: rectangle.top,
    width, height: rectangle.height }
}

async function updateViewport(id: string): Promise<boolean> {
  const bounds = surfaceBounds()
  if (bounds === null) { waitingForBounds = true; browserUnavailable.value = true; return false }
  waitingForBounds = false
  try {
    await setPreviewViewport(id, bounds, webviewOwner)
    return true
  } catch {
    if (sessionId.value === id) {
      browserReady.value = false
      browserUnavailable.value = true
      void store.refresh(props.tabId)
      if (attachedSessionId === id) {
        attachedSessionId = null
        void closePreviewWebview(id, webviewOwner).catch(() => undefined)
      }
    }
    return false
  }
}

async function attachBrowser(id: string, epoch: number): Promise<void> {
  await nextTick()
  if (epoch !== browserEpoch || sessionId.value !== id || !await updateViewport(id)) return
  if (epoch !== browserEpoch || sessionId.value !== id) return
  try {
    await openPreviewWebview(id, webviewOwner)
    if (epoch !== browserEpoch || sessionId.value !== id) {
      await closePreviewWebview(id, webviewOwner)
      return
    }
    attachedSessionId = id
    browserReady.value = true
    browserUnavailable.value = false
  } catch {
    if (epoch === browserEpoch) {
      browserUnavailable.value = true
      void store.refresh(props.tabId)
    }
  }
}

function scheduleViewport(): void {
  if (viewportTimer !== undefined) clearTimeout(viewportTimer)
  viewportTimer = setTimeout(() => {
    viewportTimer = undefined
    const id = attachedSessionId
    if (id !== null && sessionId.value === id) void updateViewport(id)
    else if (waitingForBounds && sessionId.value !== null) void attachBrowser(sessionId.value, browserEpoch)
  }, PREVIEW_VIEWPORT_THROTTLE_MS)
}

watch(sessionId, (id) => {
  if (panelClosing) return
  ++browserEpoch
  browserReady.value = false
  browserUnavailable.value = false
  waitingForBounds = false
  const previous = attachedSessionId
  attachedSessionId = null
  if (previous !== null) void closePreviewWebview(previous, webviewOwner).catch(() => {
    if (sessionId.value === previous) browserUnavailable.value = true
  })
  if (id !== null) void attachBrowser(id, browserEpoch)
}, { immediate: true })

watch(viewport, scheduleViewport)

onMounted(() => {
  if (typeof ResizeObserver === 'undefined') return
  observer = new ResizeObserver(scheduleViewport)
  if (panel.value !== null) observer.observe(panel.value)
  if (surface.value !== null) observer.observe(surface.value)
})

function clampWidth(width: number): number {
  return Math.max(PREVIEW_PANEL_MIN_WIDTH_PX, Math.min(window.innerWidth * PREVIEW_PANEL_MAX_VIEWPORT_FRACTION, width))
}

function beginResize(event: PointerEvent): void {
  dragX = event.clientX
  dragWidth = props.width
  if (event.currentTarget instanceof HTMLElement) event.currentTarget.setPointerCapture(event.pointerId)
}

function moveResize(event: PointerEvent): void {
  if (dragX !== null) emit('resize', clampWidth(dragWidth + dragX - event.clientX))
}

function endResize(): void { dragX = null }

function keyResize(event: KeyboardEvent): void {
  if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return
  event.preventDefault()
  emit('resize', clampWidth(props.width + (event.key === 'ArrowLeft' ? PREVIEW_RESIZE_STEP_PX : -PREVIEW_RESIZE_STEP_PX)))
}

watch(() => [props.tabId, props.repositoryPath, props.pullRequestId, props.revision] as const,
  () => { exportText.value = null; void store.open(props.tabId, props.repositoryPath, props.pullRequestId, props.revision) }, { immediate: true })

poll = setInterval(() => { void store.refresh(props.tabId) }, PREVIEW_POLL_MS)
onUnmounted(() => {
  ++browserEpoch
  if (poll !== undefined) clearInterval(poll)
  if (viewportTimer !== undefined) clearTimeout(viewportTimer)
  observer?.disconnect()
  const id = panelClosing ? null : attachedSessionId ?? sessionId.value
  if (id !== null) void closePreviewWebview(id, webviewOwner).catch(() => undefined)
})

async function closePanel(): Promise<void> {
  panelClosing = true
  ++browserEpoch
  const id = attachedSessionId ?? sessionId.value
  attachedSessionId = null
  if (id !== null) {
    try { await closePreviewWebview(id, webviewOwner) } catch { browserUnavailable.value = true }
  }
  emit('close')
}

function retry(): void {
  void store.open(props.tabId, props.repositoryPath, props.pullRequestId, props.revision, true)
}

function start(): void {
  if (props.repositoryPath !== null) void store.start(props.tabId, props.repositoryPath)
}

async function exportDraft(): Promise<void> {
  if (props.repositoryPath !== null) exportText.value = await store.exportDraft(props.tabId, props.repositoryPath)
}

function navigate(direction: PreviewNavigation): void {
  const id = attachedSessionId
  if (id === null || sessionId.value !== id) return
  void navigatePreview(id, direction).catch(() => {
    if (sessionId.value === id) {
      browserReady.value = false
      browserUnavailable.value = true
      void store.refresh(props.tabId)
    }
  })
}

defineExpose({ focus: async () => { await nextTick(); closeButton.value?.focus() } })
</script>

<template>
  <aside ref="panel" class="preview-panel" :style="{ width: `${width}px` }" :aria-label="copy.title" data-ui="preview.panel">
    <div class="preview-resize" role="separator" tabindex="0" aria-orientation="vertical" :aria-label="copy.resize"
      :aria-valuenow="width" :aria-valuemin="PREVIEW_PANEL_MIN_WIDTH_PX"
      @pointerdown="beginResize" @pointermove="moveResize" @pointerup="endResize" @lostpointercapture="endResize"
      @keydown="keyResize" />
    <header class="preview-header">
      <h2>{{ copy.title }}</h2>
      <GcButton ref="closeButton" :aria-label="copy.close" @click="closePanel">{{ copy.close }}</GcButton>
    </header>
    <div class="preview-meta">
      <p>{{ copy.revision }} <code>{{ revision }}</code></p>
      <p v-if="session || state?.staleRevision">{{ copy.sessionRevision }} <code>{{ session?.identity.revision ?? state?.staleRevision }}</code></p>
      <p v-if="stale">{{ copy.stale }}</p>
      <p v-else-if="state?.identity">{{ copy.current }}</p>
      <template v-if="state?.status.kind !== 'conflict'">
        <p v-if="state?.settings?.localAuthorization">{{ copy.configuration }} <code>{{ state.settings.localAuthorization.proposalSha256 }}</code></p>
        <p v-if="state?.source">{{ copy.source }} {{ state.source === 'file' ? copy.sourceFile : copy.sourceDetected }}</p>
        <p v-if="state?.settings">{{ copy.image }} <code>{{ state.settings.proposal.image }}</code></p>
        <p v-if="state?.settings">{{ copy.toolchain }} <code>{{ state.settings.proposal.toolchain }}</code></p>
        <p v-if="state?.settings">{{ copy.projectRoot }} <code>{{ state.settings.proposal.projectRoot }}</code></p>
      </template>
      <p v-if="state?.identity">{{ copy.identity }} <code>{{ state.identity.repositoryIdentity }}</code></p>
    </div>
    <div v-if="state?.source === 'detected' && state.settings" class="preview-draft">
      <label :for="`preview-draft-${tabId}`">{{ copy.draft }}</label>
      <textarea :id="`preview-draft-${tabId}`" v-model="editor" data-ui="preview.draft" spellcheck="false" />
      <p v-if="unsavedDraft">{{ copy.unsavedDraft }}</p>
      <GcButton data-ui="preview.save-draft" :disabled="state.savingDraft" @click="store.saveDetectedDraft(tabId)">{{ copy.saveDraft }}</GcButton>
      <GcButton data-ui="preview.export-draft" :disabled="state.status.kind !== 'configured' || unsavedDraft || repositoryPath === null" @click="exportDraft">{{ copy.exportDraft }}</GcButton>
      <p v-if="exportText !== null">{{ copy.exported }}</p>
      <textarea v-if="exportText !== null" :aria-label="copy.exportName" :value="exportText" readonly />
    </div>
    <div class="preview-controls">
      <GcButton v-if="state?.status.kind === 'configured' && state.settings && !state.settings.localAuthorization" data-ui="preview.approve" :disabled="stale || unsavedDraft" @click="store.approve(tabId)">{{ copy.approve }}</GcButton>
      <GcButton v-if="!active" data-ui="preview.start" :disabled="state?.starting || state?.status.kind !== 'configured' || state?.settings?.localAuthorization == null || !state?.settings?.proposal.capabilities.browser || stale || unsavedDraft"
        @click="start">{{ copy.start }}</GcButton>
      <GcButton v-if="active || state?.starting" :disabled="state?.stopping" @click="store.stop(tabId)">{{ copy.stop }}</GcButton>
      <GcButton :disabled="state?.status.kind === 'loading' || state?.starting" @click="retry">{{ copy.retry }}</GcButton>
    </div>
    <div class="preview-browser-controls" role="group" :aria-label="copy.title">
      <GcButton :disabled="!browserReady" :aria-label="copy.back" @click="navigate('back')">{{ copy.back }}</GcButton>
      <GcButton :disabled="!browserReady" :aria-label="copy.forward" @click="navigate('forward')">{{ copy.forward }}</GcButton>
      <GcButton :disabled="!browserReady" :aria-label="copy.reload" @click="navigate('reload')">{{ copy.reload }}</GcButton>
      <input :aria-label="copy.address" :value="endpoint ?? copy.browserUnavailable" readonly />
      <label>{{ copy.viewport }}
        <select v-model="viewport" :disabled="!browserReady">
          <option value="desktop">{{ copy.desktop }}</option>
          <option value="tablet">{{ copy.tablet }}</option>
          <option value="mobile">{{ copy.mobile }}</option>
        </select>
      </label>
    </div>
    <div ref="surface" class="preview-surface" role="status" data-ui="preview.surface">
      <p v-if="status && !browserReady">{{ status }}</p>
      <p v-if="active && endpoint !== null && browserUnavailable">{{ copy.browserUnavailable }}</p>
    </div>
    <section class="preview-logs" :aria-label="copy.logs">
      <h3>{{ copy.logs }}</h3>
      <p v-if="session?.droppedLogBytes">{{ copy.dropped(session.droppedLogBytes) }}</p>
      <pre>{{ logs }}</pre>
    </section>
  </aside>
</template>

<style scoped>
.preview-panel { position: absolute; z-index: 3; inset: 0 0 0 auto; display: flex; flex-direction: column; min-width: 0; max-width: 65%; border-left: 1px solid var(--gc-bd); background: var(--gc-elev); }
.preview-resize { position: absolute; inset: 0 auto 0 -5px; width: 10px; cursor: col-resize; touch-action: none; }
.preview-resize:focus-visible { outline: 2px solid var(--gc-ac); }
.preview-header, .preview-controls, .preview-browser-controls { display: flex; align-items: center; gap: var(--gc-size-8); padding: var(--gc-size-8); border-bottom: 1px solid var(--gc-bd); }
.preview-header h2 { flex: 1; font-weight: 650; }
.preview-meta { padding: var(--gc-size-8); overflow-wrap: anywhere; border-bottom: 1px solid var(--gc-bd); }
.preview-meta p { margin-bottom: var(--gc-size-4); }
.preview-draft { display: grid; gap: var(--gc-size-8); padding: var(--gc-size-8); border-bottom: 1px solid var(--gc-bd); }
.preview-draft textarea { width: 100%; min-height: var(--gc-size-96); resize: vertical; }
.preview-browser-controls { flex-wrap: wrap; }
.preview-browser-controls input { min-width: 0; flex: 1; }
.preview-surface { flex: 1; display: grid; place-content: center; padding: var(--gc-size-16); text-align: center; }
.preview-logs { max-height: 30%; overflow: auto; border-top: 1px solid var(--gc-bd); padding: var(--gc-size-8); }
.preview-logs h3 { font-weight: 650; }
.preview-logs pre { white-space: pre-wrap; overflow-wrap: anywhere; }
@media (max-width: 900px) { .preview-panel { inset: auto 0 0; width: 100% !important; max-width: none; height: 55%; border-left: 0; border-top: 1px solid var(--gc-bd); } .preview-resize { display: none; } }
</style>
