<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import { closePreviewWebview, focusPreviewInstance, getPreviewAdapter, navigatePreview, nextPreviewWebviewOwner, openPreviewWebview, setPreviewViewport } from '@/api/preview'
import {
  PREVIEW_COPY as copy, PREVIEW_LOG_CHAR_LIMIT, PREVIEW_PANEL_MAX_VIEWPORT_FRACTION,
  PREVIEW_PANEL_MIN_WIDTH_PX, PREVIEW_POLL_MS, PREVIEW_RESIZE_STEP_PX,
  PREVIEW_VIEWPORT_THROTTLE_MS, PREVIEW_TABLET_WIDTH_PX, PREVIEW_MOBILE_WIDTH_PX,
  PREVIEW_ADAPTER_PROTOCOL_VERSION,
} from '@/constants/preview'
import { usePreviewStore } from '@/stores/preview'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { PreviewAdapterSnapshot, PreviewBounds, PreviewNavigation } from '@/types/generated/bindings'

const props = withDefaults(defineProps<{
  tabId: string
  repositoryPath: string | null
  pullRequestId: string | null
  revision: string
  width: number
  sideLabel?: string
  comparisonStale?: boolean
  startAllowed?: boolean
  comparisonViewport?: 'desktop' | 'tablet' | 'mobile'
  browserVisible?: boolean
  changedPaths?: string[] | null
  changedPathsComplete?: boolean
  selectedPath?: string | null
  selectedSourceAbsent?: boolean
}>(), { browserVisible: true, startAllowed: true })
const emit = defineEmits<{ close: []; resize: [width: number]; viewportChange: [viewport: 'desktop' | 'tablet' | 'mobile'] }>()
const store = usePreviewStore()
const backgroundTasks = useBackgroundTasksStore()
const state = computed(() => store.records[props.tabId] ?? null)
const session = computed(() => {
  const current = state.value
  return current?.status.kind === 'configured' ? current.status.session : null
})
const repositoryUnavailable = computed(() => state.value?.status.kind === 'unavailable'
  && state.value.status.reason === 'repository')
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
const adapter = ref<PreviewAdapterSnapshot | null>(null)
const webviewOwner = nextPreviewWebviewOwner()
const route = ref('/')
type RouteAvailability = 'available' | 'notFoundByProbe' | 'unknown' | 'unavailable'
const routeResult = ref<{ route: string; sessionId: string | null; revision: string; availability: RouteAvailability } | null>(null)
const logs = computed(() => {
  if (repositoryUnavailable.value) return ''
  const bytes = session.value?.logs
  if (bytes === undefined) return ''
  return new TextDecoder().decode(new Uint8Array(bytes)).slice(-PREVIEW_LOG_CHAR_LIMIT)
})
const active = computed(() => session.value?.phase === 'running' || session.value?.phase === 'ready')
const needsStop = computed(() => active.value || session.value?.phase === 'stopping'
  || session.value?.guestRunning === true || state.value?.stopPendingConfirmation === true
  || state.value?.startPendingConfirmation === true || state.value?.unavailableFromSessionLookup === true
  || state.value?.liveGeneration != null)
const endpoint = computed(() => {
  const current = state.value
  const activeSession = session.value
  if (current === null || activeSession === null || repositoryUnavailable.value || !active.value
    || current.revision !== props.revision || activeSession.identity.revision !== props.revision
    || activeSession.connection !== 'connected') return null
  return activeSession.endpoint
})
const stale = computed(() => props.comparisonStale === true
  || (state.value !== null && state.value.staleRevision !== null && state.value.staleRevision !== props.revision))
const sessionId = computed(() => {
  const activeSession = session.value
  if (endpoint.value === null || activeSession === null) return null
  return JSON.stringify({ identity: activeSession.identity, generation: activeSession.generation })
})
const visibleRouteResult = computed(() => {
  const result = routeResult.value
  return result !== null && result.route === route.value
    && result.sessionId === sessionId.value && result.revision === props.revision ? result : null
})
const sourceManifest = computed(() => JSON.stringify(props.changedPaths ?? []))
const selectedSourceAbsentPath = computed(() => props.selectedSourceAbsent === true
  && props.selectedPath !== null && props.selectedPath !== undefined ? props.selectedPath : null)
const status = computed(() => {
  const current = state.value
  if (current === null || current.status.kind === 'loading') return ''
  if (current.status.kind === 'conflict' || current.status.kind === 'authorization'
    || current.status.kind === 'unavailable' || current.status.kind === 'rejected' || current.error != null) return ''
  if (current.status.kind === 'none') return copy.noConfiguration
  if (session.value?.phase === 'failed') return ''
  if (session.value?.phase === 'stopped') return copy.stopped
  if (active.value && endpoint.value !== null) return copy.running
  if (active.value) return ''
  if (current.settings === null) return copy.noConfiguration
  if (current.settings.localAuthorization === null) return copy.authorization
  if (!current.settings.proposal.capabilities.browser) return ''
  return copy.noSession
})
let poll: ReturnType<typeof setInterval> | undefined
let observer: ResizeObserver | undefined
let viewportTimer: ReturnType<typeof setTimeout> | undefined
let attachedSessionId: string | null = null
let attachedSourceManifest: string | null = null
let sourceSyncing = false
let browserEpoch = 0
let routeEpoch = 0
let adapterPollToken = 0
let waitingForBounds = false
let panelClosing = false
let dragX: number | null = null
let dragWidth = 0
const visibleAdapter = computed(() => browserReady.value && attachedSessionId === sessionId.value ? adapter.value : null)
const changedFilesUnavailable = computed(() => visibleAdapter.value?.adapterName === 'vue'
  && (props.changedPaths === null || props.changedPaths === undefined || props.changedPathsComplete === false))
const svelteChangedPaths = computed(() => {
  if (visibleAdapter.value?.adapterName !== 'svelte' || props.changedPathsComplete !== true
    || props.changedPaths == null) return null
  return props.changedPaths.filter(path => path.endsWith('.svelte'))
})
const mappedInstances = computed(() => {
  const snapshot = visibleAdapter.value
  if (snapshot?.status !== 'available' || changedFilesUnavailable.value) return []
  if (snapshot.adapterName === 'svelte') {
    const paths = svelteChangedPaths.value
    const root = state.value?.settings?.proposal.projectRoot
    if (paths === null || root == null) return []
    const prefix = root === '.' ? '' : `${root}/`
    const changed = new Set(paths)
    return snapshot.instances.filter(instance => changed.has(`${prefix}${instance.source.path}`))
  }
  if (props.changedPaths === null) return []
  const changed = props.changedPaths === undefined ? null : new Set(props.changedPaths)
  return snapshot.instances.filter(instance =>
    (changed === null || changed.has(instance.source.path))
    && (snapshot.adapterName === 'vue' || props.selectedPath === null
      || props.selectedPath === undefined || instance.source.path === props.selectedPath))
})
const unmappedPaths = computed(() => {
  if (changedFilesUnavailable.value || props.changedPaths === null || props.changedPaths === undefined || visibleAdapter.value?.status !== 'available'
    || visibleAdapter.value.adapterName !== 'vue') return []
  const mapped = new Set(visibleAdapter.value.instances.map(instance => instance.source.path))
  return [...new Set(props.changedPaths.filter(path => path.endsWith('.vue') && !mapped.has(path)))]
})
const changedMappingStatus = computed<'available' | 'unsupported' | 'unavailable'>(() => {
  if (visibleAdapter.value?.status === 'unsupported') return 'unsupported'
  if (visibleAdapter.value?.status !== 'available' || props.changedPaths === null || changedFilesUnavailable.value
    || (visibleAdapter.value.adapterName === 'svelte'
      && (svelteChangedPaths.value === null || state.value?.settings?.proposal.projectRoot == null))) return 'unavailable'
  return mappedInstances.value.length > 0 ? 'available' : 'unsupported'
})
const adapterMessage = computed(() => {
  if (visibleAdapter.value === null) return ''
  switch (visibleAdapter.value.status) {
    case 'available': return copy.adapterReady(visibleAdapter.value.adapterName ?? '', visibleAdapter.value.adapterVersion ?? '')
    case 'unsupported': return ''
    case 'error': return ''
    case 'unavailable': return ''
    default: return copy.adapterAbsent
  }
})
watch(visibleRouteResult, result => {
  if (result === null || result.availability === 'available') return
  backgroundTasks.warn({ kind: 'component-progress', repoPath: props.repositoryPath,
    subject: copy.route, identityKey: JSON.stringify([props.tabId, result.route]), detail: result.route },
  result.availability === 'notFoundByProbe' ? copy.routeNotFoundByProbe(result.route)
    : result.availability === 'unknown' ? copy.routeUnknown : copy.routeUnavailable)
})
watch(browserUnavailable, unavailable => {
  if (unavailable) backgroundTasks.warn({ kind: 'component-progress', repoPath: props.repositoryPath,
    subject: copy.title, identityKey: `${props.tabId}:browser` }, copy.browserUnavailable)
})
watch(visibleAdapter, snapshot => {
  if (snapshot?.status !== 'error' && snapshot?.status !== 'unavailable' && snapshot?.status !== 'unsupported') return
  backgroundTasks.warn({ kind: 'component-progress', repoPath: props.repositoryPath,
    subject: copy.adapter, identityKey: `${props.tabId}:adapter` },
  snapshot.status === 'error' ? copy.adapterError : snapshot.status === 'unsupported' ? copy.adapterUnsupported : copy.adapterUnavailable)
})
watch(() => {
  const snapshot = visibleAdapter.value
  return snapshot?.status === 'available' && (changedFilesUnavailable.value
    || snapshot.adapterName === 'svelte' && svelteChangedPaths.value === null
    || snapshot.adapterName !== 'svelte' && props.changedPaths === null)
}, unavailable => {
  if (unavailable) backgroundTasks.warn({ kind: 'component-progress', repoPath: props.repositoryPath,
    subject: copy.title, identityKey: 'changed-files' }, copy.adapterChangedFilesUnavailable)
}, { immediate: true })
watch(() => visibleAdapter.value?.adapterName === 'svelte' && state.value?.settings?.proposal.projectRoot == null,
  unavailable => {
    if (unavailable) backgroundTasks.warn({ kind: 'component-progress', repoPath: props.repositoryPath,
      subject: copy.title, identityKey: 'project-root' }, copy.adapterUnavailable)
  }, { immediate: true })
watch(selectedSourceAbsentPath, path => {
  if (path !== null) backgroundTasks.warn({ kind: 'component-progress', repoPath: props.repositoryPath,
    subject: copy.adapter, identityKey: JSON.stringify([props.tabId, path]), detail: path }, copy.sourceAbsentAtRevision(path))
}, { immediate: true })
watch(stale, unavailable => {
  if (unavailable) backgroundTasks.warn({ kind: 'component-progress', repoPath: props.repositoryPath,
    subject: copy.title, identityKey: `${props.tabId}:stale` }, copy.stale)
}, { immediate: true })
const unreportedSveltePaths = computed(() => {
  const paths = svelteChangedPaths.value
  if (paths === null) return []
  const root = state.value?.settings?.proposal.projectRoot
  if (root === undefined || root === null) return []
  const prefix = root === '.' ? '' : `${root}/`
  const mapped = new Set(mappedInstances.value.map(instance => `${prefix}${instance.source.path}`))
  return paths.filter(path => !mapped.has(path))
})

function loseBrowser(id: string): void {
  if (sessionId.value !== id) return
  ++adapterPollToken
  browserReady.value = false
  browserUnavailable.value = true
  adapter.value = null
  if (attachedSessionId === id) {
    attachedSessionId = null
    void closePreviewWebview(id, webviewOwner).catch(() => undefined)
  }
  void store.refresh(props.tabId)
}

function browserIsVisible(): boolean { return props.browserVisible }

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
  if (!browserIsVisible()) return false
  const bounds = surfaceBounds()
  if (bounds === null) {
    waitingForBounds = true
    if (attachedSessionId === id) loseBrowser(id)
    else browserUnavailable.value = true
    return false
  }
  waitingForBounds = false
  try {
    await setPreviewViewport(id, bounds, webviewOwner)
    if (!browserIsVisible()) {
      await setPreviewViewport(id, null, webviewOwner)
      return false
    }
    return true
  } catch {
    loseBrowser(id)
    return false
  }
}

async function attachBrowser(id: string, epoch: number): Promise<void> {
  await nextTick()
  if (epoch !== browserEpoch || sessionId.value !== id || !await updateViewport(id)) return
  if (epoch !== browserEpoch || sessionId.value !== id || !browserIsVisible()) return
  try {
    const paths = [...(props.changedPaths ?? [])]
    const manifest = JSON.stringify(paths)
    await openPreviewWebview(id, webviewOwner, paths)
    if (epoch !== browserEpoch || sessionId.value !== id) {
      await closePreviewWebview(id, webviewOwner)
      return
    }
    attachedSessionId = id
    if (!browserIsVisible()) await setPreviewViewport(id, null, webviewOwner)
    attachedSourceManifest = manifest
    browserReady.value = true
    browserUnavailable.value = false
    void refreshAdapter(id)
    if (sourceManifest.value !== manifest) void syncSourceManifest(id)
  } catch {
    if (epoch === browserEpoch) {
      loseBrowser(id)
    }
  }
}

async function syncSourceManifest(id: string): Promise<void> {
  if (sourceSyncing || attachedSessionId !== id || !browserReady.value) return
  sourceSyncing = true
  const epoch = browserEpoch
  try {
    while (epoch === browserEpoch && attachedSessionId === id && sessionId.value === id
      && sourceManifest.value !== attachedSourceManifest) {
      const paths = [...(props.changedPaths ?? [])]
      const manifest = JSON.stringify(paths)
      try {
        await openPreviewWebview(id, webviewOwner, paths)
      } catch {
        if (epoch === browserEpoch && attachedSessionId === id) {
          const snapshot = await refreshAdapter(id)
          if (epoch !== browserEpoch || attachedSessionId !== id) break
          if (snapshot?.status !== 'unavailable') {
            loseBrowser(id)
            break
          }
          adapter.value = snapshot
          attachedSourceManifest = manifest
          if (attachedSessionId === id && sourceManifest.value !== manifest) continue
        }
        break
      }
      if (epoch === browserEpoch && attachedSessionId === id) {
        attachedSourceManifest = manifest
        await refreshAdapter(id)
      }
    }
  } finally {
    if (epoch === browserEpoch) sourceSyncing = false
  }
}

async function refreshAdapter(id: string): Promise<PreviewAdapterSnapshot | null> {
  if (attachedSessionId !== id || sessionId.value !== id || !browserReady.value) return null
  const token = ++adapterPollToken
  try {
    const next = await getPreviewAdapter(id, props.changedPaths ?? null)
    if (token === adapterPollToken && attachedSessionId === id && sessionId.value === id && browserReady.value) adapter.value = next
    return next
  } catch {
    if (token === adapterPollToken && attachedSessionId === id && sessionId.value === id) adapter.value = null
    return null
  }
}

async function focusInstance(instanceId: string): Promise<void> {
  const id = attachedSessionId
  if (id === null || sessionId.value !== id) return
  try {
    await focusPreviewInstance(id, instanceId)
  } catch {
    await refreshAdapter(id)
  }
}

function scheduleViewport(): void {
  if (viewportTimer !== undefined) clearTimeout(viewportTimer)
  viewportTimer = setTimeout(() => {
    viewportTimer = undefined
    const id = attachedSessionId
    if (!browserIsVisible()) return
    if (id !== null && sessionId.value === id) void updateViewport(id)
    else if (waitingForBounds && sessionId.value !== null) void attachBrowser(sessionId.value, browserEpoch)
  }, PREVIEW_VIEWPORT_THROTTLE_MS)
}

watch(sessionId, (id) => {
  if (panelClosing) return
  ++browserEpoch
  ++routeEpoch
  ++adapterPollToken
  browserReady.value = false
  browserUnavailable.value = false
  routeResult.value = null
  adapter.value = null
  waitingForBounds = false
  const previous = attachedSessionId
  attachedSessionId = null
  attachedSourceManifest = null
  sourceSyncing = false
  if (previous !== null) void closePreviewWebview(previous, webviewOwner).catch(() => {
    if (sessionId.value === previous) browserUnavailable.value = true
  })
  if (id !== null && browserIsVisible()) void attachBrowser(id, browserEpoch)
}, { immediate: true })

watch(viewport, scheduleViewport)
watch(() => props.browserVisible, async visible => {
  const id = sessionId.value
  if (id === null) return
  if (visible === false) {
    if (attachedSessionId === id) {
      try { await setPreviewViewport(id, null, webviewOwner) } catch {
        if (sessionId.value === id) browserUnavailable.value = true
      }
    }
    return
  }
  await nextTick()
  if (sessionId.value !== id) return
  if (attachedSessionId === id) void updateViewport(id)
  else void attachBrowser(id, browserEpoch)
})
watch(route, () => { ++routeEpoch; routeResult.value = null }, { flush: 'sync' })
watch(repositoryUnavailable, unavailable => {
  if (!unavailable) return
  ++routeEpoch
  routeResult.value = null
}, { flush: 'sync' })
watch(viewport, value => emit('viewportChange', value))
watch(() => props.comparisonViewport, value => {
  if (value !== undefined && viewport.value !== value) viewport.value = value
}, { immediate: true })
watch(sourceManifest, () => {
  if (attachedSessionId !== null) void syncSourceManifest(attachedSessionId)
})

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

poll = setInterval(() => {
  void store.refresh(props.tabId)
  if (attachedSessionId !== null) void refreshAdapter(attachedSessionId)
}, PREVIEW_POLL_MS)
onUnmounted(() => {
  ++browserEpoch
  ++adapterPollToken
  browserReady.value = false
  adapter.value = null
  attachedSourceManifest = null
  if (poll !== undefined) clearInterval(poll)
  if (viewportTimer !== undefined) clearTimeout(viewportTimer)
  observer?.disconnect()
  const id = panelClosing ? null : attachedSessionId ?? sessionId.value
  if (id !== null) void closePreviewWebview(id, webviewOwner).catch(() => undefined)
})

async function closePanel(): Promise<void> {
  panelClosing = true
  ++browserEpoch
  ++adapterPollToken
  browserReady.value = false
  adapter.value = null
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
  if (props.repositoryPath !== null && !stale.value && props.startAllowed !== false) void store.start(props.tabId, props.repositoryPath)
}

async function exportDraft(): Promise<void> {
  if (props.repositoryPath !== null) exportText.value = await store.exportDraft(props.tabId, props.repositoryPath)
}

function navigate(direction: PreviewNavigation): void {
  const id = attachedSessionId
  if (id === null || sessionId.value !== id) return
  void navigatePreview(id, direction).catch(() => {
    loseBrowser(id)
  })
}

async function openRoute(path: string): Promise<void> {
  route.value = path
  const request = ++routeEpoch
  const id = attachedSessionId
  if (id === null || sessionId.value !== id) {
    routeResult.value = { route: path, sessionId: sessionId.value, revision: props.revision, availability: 'unavailable' }
    return
  }
  try {
    const availability = await navigatePreview(id, { route: { path } })
    if (sessionId.value === id && routeEpoch === request && route.value === path) {
      routeResult.value = { route: path, sessionId: id, revision: props.revision, availability }
    }
  } catch {
    if (sessionId.value === id && routeEpoch === request && route.value === path) {
      routeResult.value = { route: path, sessionId: id, revision: props.revision, availability: 'unavailable' }
      void store.refresh(props.tabId)
    }
  }
}

function navigateRoute(): void { void openRoute(route.value) }

defineExpose({ focus: async () => { await nextTick(); closeButton.value?.focus() }, openRoute })
</script>

<template>
  <aside ref="panel" class="preview-panel" :style="{ width: `${width}px` }" :aria-label="copy.title" data-ui="preview.panel">
    <div class="preview-resize" role="separator" tabindex="0" aria-orientation="vertical" :aria-label="copy.resize"
      :aria-valuenow="width" :aria-valuemin="PREVIEW_PANEL_MIN_WIDTH_PX"
      @pointerdown="beginResize" @pointermove="moveResize" @pointerup="endResize" @lostpointercapture="endResize"
      @keydown="keyResize" />
    <header class="preview-header">
      <h2>{{ sideLabel ?? copy.title }}</h2>
      <GcButton ref="closeButton" :aria-label="copy.close" @click="closePanel">{{ copy.close }}</GcButton>
    </header>
    <div v-if="!repositoryUnavailable" class="preview-meta">
      <p>{{ copy.revision }} <code>{{ revision }}</code></p>
      <p v-if="session || state?.staleRevision">{{ copy.sessionRevision }} <code>{{ session?.identity.revision ?? state?.staleRevision }}</code></p>
      <p v-else-if="state?.identity">{{ copy.current }}</p>
      <template v-if="state?.status.kind !== 'conflict'">
        <p v-if="state?.settings?.localAuthorization">{{ copy.configuration }} <code>{{ state.settings.localAuthorization.proposalSha256 }}</code></p>
        <p v-if="state?.source">{{ copy.source }} {{ state.source === 'file' ? copy.sourceFile : copy.sourceDetected }}</p>
        <p v-if="state?.settings">{{ copy.image }} <code>{{ state.settings.proposal.image }}</code></p>
        <p v-if="state?.settings">{{ copy.toolchain }} <code>{{ state.settings.proposal.toolchain }}</code></p>
        <p v-if="state?.settings">{{ copy.projectRoot }} <code>{{ state.settings.proposal.projectRoot }}</code></p>
        <p v-if="state?.settings">{{ copy.installCommand }} <code>{{ state.settings.proposal.install.executable }} {{ state.settings.proposal.install.args.join(' ') }}</code></p>
        <p v-if="state?.settings">{{ copy.serviceCommand }} <code>{{ state.settings.proposal.start.executable }} {{ state.settings.proposal.start.args.join(' ') }}</code></p>
        <p v-if="state?.settings">{{ copy.readinessRoute }} <code>{{ state.settings.proposal.readiness.port }}{{ state.settings.proposal.readiness.route }}</code></p>
        <p v-if="state?.settings?.proposal.requirements.length">{{ copy.requirements }}
          <span v-for="requirement in state.settings.proposal.requirements" :key="requirement.name">
            {{ requirement.seedData ? copy.seededRequirement(requirement.name) : requirement.name }}
          </span>
        </p>
      </template>
      <p v-if="state?.identity">{{ copy.identity }} <code>{{ state.identity.repositoryIdentity }}</code></p>
    </div>
    <div v-if="!repositoryUnavailable && state?.source === 'detected' && state.settings" class="preview-draft">
      <label :for="`preview-draft-${tabId}`">{{ copy.draft }}</label>
      <textarea :id="`preview-draft-${tabId}`" v-model="editor" data-ui="preview.draft" spellcheck="false" />
      <p v-if="unsavedDraft">{{ copy.unsavedDraft }}</p>
      <GcButton data-ui="preview.save-draft" :disabled="state.savingDraft" @click="store.saveDetectedDraft(tabId)">{{ copy.saveDraft }}</GcButton>
      <GcButton data-ui="preview.export-draft" :disabled="state.status.kind !== 'configured' || unsavedDraft || repositoryPath === null" @click="exportDraft">{{ copy.exportDraft }}</GcButton>
      <p v-if="exportText !== null">{{ copy.exported }}</p>
      <textarea v-if="exportText !== null" :aria-label="copy.exportName" :value="exportText" readonly />
    </div>
    <div class="preview-controls">
      <GcButton v-if="state?.status.kind === 'configured' && state.settings && !state.settings.localAuthorization" data-ui="preview.approve" :disabled="stale || unsavedDraft || startAllowed === false" @click="store.approve(tabId)">{{ copy.approve }}</GcButton>
      <GcButton v-if="!needsStop && !repositoryUnavailable" data-ui="preview.start" :disabled="state?.starting || state?.status.kind !== 'configured' || state?.settings?.localAuthorization == null || !state?.settings?.proposal.capabilities.browser || stale || unsavedDraft || startAllowed === false"
        @click="start">{{ copy.start }}</GcButton>
      <GcButton v-if="needsStop || state?.starting" :disabled="state?.stopping" @click="store.stop(tabId)">{{ copy.stop }}</GcButton>
      <GcButton :disabled="state?.status.kind === 'loading' || state?.starting" @click="retry">{{ copy.retry }}</GcButton>
    </div>
    <div v-if="!repositoryUnavailable" class="preview-browser-controls" role="group" :aria-label="copy.title">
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
      <label>{{ copy.route }}
        <input v-model="route" :aria-label="copy.route" :disabled="!browserReady" @keydown.enter="navigateRoute" />
      </label>
      <GcButton :disabled="!browserReady" :aria-label="copy.openRoute" @click="navigateRoute">{{ copy.openRoute }}</GcButton>
    </div>
    <div ref="surface" class="preview-surface" role="status" data-ui="preview.surface">
      <p v-if="status && (!browserReady || repositoryUnavailable)">{{ status }}</p>
    </div>
    <section v-if="!repositoryUnavailable" class="preview-adapter" :aria-label="copy.adapter" :data-mapping-status="changedMappingStatus" data-ui="preview.adapter">
      <h3>{{ copy.adapter }}</h3>
      <p>{{ copy.adapterProtocol(PREVIEW_ADAPTER_PROTOCOL_VERSION) }}</p>
      <p>{{ adapterMessage }}</p>
      <p v-if="visibleAdapter?.adapterName && visibleAdapter.adapterVersion && visibleAdapter.status !== 'available'">{{ copy.adapterReady(visibleAdapter.adapterName, visibleAdapter.adapterVersion) }}</p>
      <p v-if="visibleAdapter?.buildMode === 'developmentSsrHydrated'">{{ copy.adapterSsr }}</p>
      <p v-if="visibleAdapter?.buildMode === 'productionNoMetadata'">{{ copy.adapterProduction }}</p>
      <template v-if="visibleAdapter?.status === 'available'">
        <p v-if="!visibleAdapter.capabilities.includes('focus')">{{ copy.adapterNoFocus }}</p>
        <p v-else-if="mappedInstances.length === 0" data-state="unsupported">{{ visibleAdapter.adapterName === 'svelte' && visibleAdapter.instances.length > 0 ? copy.adapterNoChangedInstances : visibleAdapter.adapterName === 'vue' && changedPaths !== undefined ? copy.adapterNoChangedInstances : props.selectedPath ? copy.adapterSourceUnsupported : copy.adapterEmpty }}</p>
        <ul v-else>
          <li v-for="instance in mappedInstances" :key="instance.instanceId">
            <code>{{ visibleAdapter.adapterName === 'vue' && instance.source.evidence === 'runtimeComponent' ? instance.source.path : copy.adapterSource(instance.source.path, instance.source.line, instance.source.column) }}</code>
            <span>{{ instance.instanceId }}</span>
            <GcButton v-if="visibleAdapter.capabilities.includes('focus')" :aria-label="`${copy.adapterFocus}: ${instance.instanceId}`"
              @click="focusInstance(instance.instanceId)">{{ copy.adapterFocus }}</GcButton>
          </li>
        </ul>
        <p v-if="unmappedPaths.length > 0">{{ copy.adapterUnmappedChanged(unmappedPaths.length) }}</p>
        <p v-for="path in unreportedSveltePaths" :key="path">{{ copy.adapterSourceNotReported(path) }}</p>
        <div v-if="visibleAdapter.routeCandidates.length > 0">
          <h4>{{ copy.adapterRoutes }}</h4>
          <p>{{ copy.adapterRoutesHint }}</p>
          <ul><li v-for="candidate in visibleAdapter.routeCandidates" :key="candidate.route"><code>{{ candidate.route }}</code></li></ul>
        </div>
      </template>
    </section>
    <section v-if="!repositoryUnavailable" class="preview-logs" :aria-label="copy.logs">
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
.preview-adapter { max-height: 30%; overflow: auto; border-top: 1px solid var(--gc-bd); padding: var(--gc-size-8); }
.preview-adapter li { display: flex; align-items: center; gap: var(--gc-size-8); }
.preview-adapter li code { overflow-wrap: anywhere; }
.preview-logs h3 { font-weight: 650; }
.preview-logs pre { white-space: pre-wrap; overflow-wrap: anywhere; }
@media (max-width: 900px) { .preview-panel { inset: auto 0 0; width: 100% !important; max-width: none; height: 55%; border-left: 0; border-top: 1px solid var(--gc-bd); } .preview-resize { display: none; } }
</style>
