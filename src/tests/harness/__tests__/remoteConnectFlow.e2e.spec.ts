import { graphData } from '@/tests/support/graphData'
import { DOMWrapper, flushPromises } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import { buildIpcCommands } from '@/tests/harness/ipcHarness'
import { appSettings } from '@/tests/support/reviewAnalysisFixtures'
import {
  expectNoClippingAncestor,
  expectSurfaceStaysMountedAfterActivation,
  expectTransientStatusSettles,
} from '@/tests/harness/invariants'
import { mountRealApp } from '@/tests/harness/mountApp'
import { REMOTE_CONNECTION_PRESENTATION_COPY } from '@/constants/remoteConnect'
import type { IpcError, RemoteConnectionCatalog, Result } from '@/types/generated/bindings'

const fixtureData = vi.hoisted(() => {
  const SESSION = 'session_a_1234567'
  const INCARNATION = 'incarnation_12345'
  const GRANT = 'grant_12345678901'
  const ENDPOINT = `remote://${SESSION.length}-${SESSION}-${INCARNATION}/${GRANT}`
  const HOST_ALIAS = 'box-96core'
  const REMOTE_PATH = '/home/ada/project'
  const HEAD_SHA = 'a'.repeat(40)
  const signature = { name: 'QA Author', email: 'qa@example.invalid', timestamp: 1_788_512_400, offsetMinutes: 0 }
  return {
    SESSION, INCARNATION, GRANT, ENDPOINT, HOST_ALIAS, REMOTE_PATH, HEAD_SHA,
    WORKER_OUTPUT_SUBSCRIPTION_ID: 1,
    WORKER_OUTPUT_LIMIT: 64,
    COMMITS: [{ sha: HEAD_SHA, parents: [], author: signature, committer: signature, summary: 'Initial commit', body: null }],
    BRANCHES: [{
      name: 'main', fullName: 'refs/heads/main', kind: 'localBranch' as const, remoteName: null,
      targetSha: HEAD_SHA, isHead: true, upstream: null, ahead: 0, behind: 0,
    }],
    STATUS: { head: 'main', headSha: HEAD_SHA, detached: false, entries: [] },
  }
})

const windowEvents = vi.hoisted(() => {
  const handlers = new Map<string, Set<(event: { payload: unknown }) => void>>()
  return {
    listen: (eventName: string, handler: (event: { payload: unknown }) => void) => {
      const set = handlers.get(eventName) ?? new Set()
      set.add(handler)
      handlers.set(eventName, set)
      return Promise.resolve(() => { handlers.get(eventName)?.delete(handler) })
    },
    dispatch: (eventName: string, payload: unknown) => {
      for (const handler of handlers.get(eventName) ?? []) handler({ payload })
    },
  }
})

vi.mock('@/types/generated/bindings', () => ({
  commands: buildIpcCommands({
    getGuiBusPrincipal: async () => ({ status: 'ok', data: 'gui-human' }),
    getAppSettings: async () => ({
      status: 'ok',
      data: appSettings(),
    }),
    saveAppSettings: async () => ({ status: 'ok', data: null }),
    saveWorkspaceSession: async () => ({ status: 'ok', data: null }),
    listSshConfigHosts: async () => ({
      status: 'ok',
      data: { schemaVersion: 1, hosts: [{ alias: fixtureData.HOST_ALIAS, hostname: null, user: null, port: null }] },
    }),
    registerWindow: async () => ({ status: 'ok', data: null }),
    closeWindow: async () => ({ status: 'ok', data: null }),
    subscribeRemoteWorkerOutput: vi.fn(async () => ({
      status: 'ok' as const,
      data: {
        id: fixtureData.WORKER_OUTPUT_SUBSCRIPTION_ID,
        unacknowledgedLimit: fixtureData.WORKER_OUTPUT_LIMIT,
      },
    })),
    connect: vi.fn(async (): Promise<Result<RemoteConnectionCatalog, IpcError>> => ({
      status: 'ok',
      data: {
        schemaVersion: 1,
        sessionId: fixtureData.SESSION,
        incarnation: fixtureData.INCARNATION,
        daemonVersion: 'daemon-1', resourceBundleStatus: 'available',
        resourceStagingJob: { queryKey: `remote-resource-staging:${fixtureData.SESSION}:${fixtureData.INCARNATION}`, sequence: 1 },
        repositories: [
          {
            endpoint: fixtureData.ENDPOINT,
            grantId: fixtureData.GRANT,
            label: 'gitvane',
            repositoryPath: fixtureData.REMOTE_PATH,
          },
        ],
      },
    })),
    getJobProgress: vi.fn(async () => ({ status: 'error' as const, error: { code: 'job_not_found', message: 'Job is not registered' } })),
    getRepositoryChangeToken: vi.fn(async () => ({ status: 'ok' as const, data: fixtureData.HEAD_SHA })),
    getCommitGraph: vi.fn(async () => ({ status: 'ok' as const, data: graphData(fixtureData.COMMITS) })),
    listBranches: async () => ({ status: 'ok', data: fixtureData.BRANCHES }),
    getRepositoryStatus: async () => ({ status: 'ok', data: fixtureData.STATUS }),
    listWorktrees: async () => ({ status: 'ok', data: [] }),
  }),
  PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 },
}))
vi.mock('@tauri-apps/api/core', () => ({
  isTauri: () => true,
  Channel: class { onmessage = () => undefined },
}))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({
  listen: windowEvents.listen,
  onFocusChanged: vi.fn().mockResolvedValue(() => undefined),
  onCloseRequested: vi.fn().mockResolvedValue(() => undefined),
}) }))

const { commands } = await import('@/types/generated/bindings')
const { REMOTE_EVENT_NAME } = await import('@/composables/remoteRepositoryEvents')

const MENU_TRIGGER_SELECTOR = '[data-ui="repo-source.group"] [data-ui="menu-button.trigger"]'
const MENU_PANEL_SELECTOR = '[data-ui="menu-button.panel"]'
const REMOTE_TRIGGER_SELECTOR = '[data-ui="repo-source.remote"]'
const LIST_STEP_SELECTOR = '[data-ui="remote-connect.list-step"]'
const HOST_OPTION_SELECTOR = '[data-ui="remote-connect.host-option"]'
const PATH_INPUT_SELECTOR = '[data-ui="remote-connect.path"]'
const LABEL_INPUT_SELECTOR = '[data-ui="remote-connect.label"]'
const FORM_SELECTOR = '[data-ui="remote-connect.form"]'
const SUBMIT_SELECTOR = '[data-ui="remote-connect.submit"]'
const HEALTH_PILL_SELECTOR = '[data-ui="workspace-tab-health"]'

function invalidatedEvent() {
  return {
    schemaVersion: 1,
    endpoint: fixtureData.ENDPOINT,
    sessionId: fixtureData.SESSION,
    incarnation: fixtureData.INCARNATION,
    event: { type: 'invalidated' as const, epoch: '1', sequence: '1', generation: '1', kind: 'changed' as const },
  }
}

describe('remote connect flow, driven through the real App shell', () => {
  afterEach(() => {
    vi.restoreAllMocks()
  })

  it('opens the topbar menu without ancestor clipping, connects to a host, opens the remote repository, and settles the workspace tab pill after the triggered refresh', async () => {
    const { wrapper } = mountRealApp()
    await flushPromises()
    await nextTick()
    expect(commands.subscribeRemoteWorkerOutput).toHaveBeenCalledTimes(1)

    const triggers = wrapper.findAll(MENU_TRIGGER_SELECTOR)
    expect(triggers).toHaveLength(1)
    await triggers[0]!.trigger('click')
    await nextTick()

    const menuPanel = document.querySelector(MENU_PANEL_SELECTOR)
    if (menuPanel === null) throw new Error('NGG-62: repo-source menu panel did not render')
    expectNoClippingAncestor(menuPanel)
    expect(menuPanel.parentElement).toBe(document.body)

    await expectSurfaceStaysMountedAfterActivation({
      activate: () => {
        const remoteTrigger = document.querySelector<HTMLButtonElement>(REMOTE_TRIGGER_SELECTOR)
        if (remoteTrigger === null) throw new Error('NGG-62: "Connect to remote..." menu item did not render')
        remoteTrigger.click()
      },
      locate: () => document.querySelector(LIST_STEP_SELECTOR),
      settle: async () => { await flushPromises() },
    })

    const hostOptions = document.querySelectorAll(HOST_OPTION_SELECTOR)
    expect(hostOptions).toHaveLength(1)
    expect(hostOptions[0]!.getAttribute('data-host-alias')).toBe(fixtureData.HOST_ALIAS)
    ;(hostOptions[0] as HTMLElement).click()
    await nextTick()

    const pathInput = document.querySelector<HTMLInputElement>(PATH_INPUT_SELECTOR)
    const labelInput = document.querySelector<HTMLInputElement>(LABEL_INPUT_SELECTOR)
    if (pathInput === null || labelInput === null) throw new Error('NGG-62: details step inputs did not render')
    await new DOMWrapper(pathInput).setValue(fixtureData.REMOTE_PATH)
    await new DOMWrapper(labelInput).setValue('gitvane')

    const submit = document.querySelector<HTMLButtonElement>(SUBMIT_SELECTOR)
    if (submit === null) throw new Error('NGG-62: submit button did not render')
    const form = document.querySelector<HTMLFormElement>(FORM_SELECTOR)
    if (form === null) throw new Error('NGG-62: connect form did not render')
    expect(form.checkValidity()).toBe(true)
    expect(submit.disabled).toBe(false)
    await new DOMWrapper(form).trigger('submit')
    await flushPromises()
    await nextTick()
    await flushPromises()

    expect(commands.connect).toHaveBeenCalledTimes(1)
    await vi.waitFor(() => expect(wrapper.findAll(HEALTH_PILL_SELECTOR)).toHaveLength(1))
    const pills = wrapper.findAll(HEALTH_PILL_SELECTOR)
    expect(pills).toHaveLength(1)
    expect(pills[0]!.attributes('aria-label')).toBe(REMOTE_CONNECTION_PRESENTATION_COPY.connected)

    let resolveGraph!: (value: Awaited<ReturnType<typeof commands.getCommitGraph>>) => void
    vi.mocked(commands.getCommitGraph).mockImplementationOnce(() => new Promise(resolve => { resolveGraph = resolve }))
    vi.mocked(commands.getRepositoryChangeToken).mockResolvedValue({ status: 'ok', data: 'b'.repeat(fixtureData.HEAD_SHA.length) })

    const resting = await expectTransientStatusSettles({
      read: () => {
        const label = wrapper.get(HEALTH_PILL_SELECTOR).attributes('aria-label')
        if (label === undefined) throw new Error('Workspace tab health label is missing')
        return label
      },
      transient: REMOTE_CONNECTION_PRESENTATION_COPY.syncing,
      trigger: () => { windowEvents.dispatch(REMOTE_EVENT_NAME, invalidatedEvent()) },
      settle: async () => {
        await vi.waitFor(() => expect(resolveGraph).toBeTypeOf('function'))
        resolveGraph({ status: 'ok', data: graphData(fixtureData.COMMITS) })
      },
    })
    expect(resting).toBe(REMOTE_CONNECTION_PRESENTATION_COPY.connected)

    wrapper.unmount()
  })
})
