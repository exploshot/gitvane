import { afterEach, describe, expect, it, vi } from 'vitest'

import { approveRemoteConsent, fill, invokeTyped } from '@/tests/harness/nativeMcpDriver'

const getApplicationIdentity = vi.hoisted(() => vi.fn(async () => ({ status: 'ok', data: null })))
vi.mock('@/types/generated/bindings', () => ({ commands: { getApplicationIdentity } }))

const expected = {
  host: 'fixture.example',
  user: 'fixture-user',
  port: '22',
  stagingPath: '/tmp/fixture-stage',
  executableName: 'gitvane-agent',
  runtimePath: '/opt/gitvane/bin/gitvane-agent',
  runsAsUserNotice: 'Runs as your own SSH account.',
  artifacts: [{ target: 'linux-x64', version: '1.2.3', sha256: 'a'.repeat(64) }],
}

function mountConsent(): HTMLButtonElement {
  document.body.innerHTML = `
    <div role="alertdialog">
      <div data-ui="remote-consent.body">
        <span data-ui="remote-consent.host">${expected.host}</span>
        <span data-ui="remote-consent.user">${expected.user}</span>
        <span data-ui="remote-consent.port">${expected.port}</span>
        <span data-ui="remote-consent.staging-path">${expected.stagingPath}</span>
        <span data-ui="remote-consent.executable-name">${expected.executableName}</span>
        <span data-ui="remote-consent.runtime-path">${expected.runtimePath}</span>
        <span data-ui="remote-consent.runs-as-user">${expected.runsAsUserNotice}</span>
        <div data-ui="remote-consent.artifact">
          <span data-ui="remote-consent.artifact-target">${expected.artifacts[0]!.target}</span>
          <span data-ui="remote-consent.artifact-version">${expected.artifacts[0]!.version}</span>
          <code data-ui="remote-consent.artifact-digest" title="${expected.artifacts[0]!.sha256}"></code>
        </div>
        <button data-ui="remote-consent.approve"></button>
      </div>
    </div>`
  const button = document.querySelector<HTMLButtonElement>('[data-ui="remote-consent.approve"]')
  if (button === null) throw new Error('Fixture button is missing')
  return button
}

afterEach(() => {
  document.body.innerHTML = ''
  vi.clearAllMocks()
})

describe('native MCP driver', () => {
  it('approves only the exact rendered destination, notice and artifacts', () => {
    const button = mountConsent()
    let clicks = 0
    button.addEventListener('click', () => { clicks += 1 })
    const artifacts = document.querySelectorAll('[data-ui="remote-consent.artifact"]')
    expect(artifacts.length).toBe(1)
    approveRemoteConsent(expected)
    expect(clicks).toBe(1)
  })

  it.each([
    ['host', 'other.example'],
    ['user', 'other-user'],
    ['port', '2222'],
    ['staging-path', '/tmp/other-stage'],
    ['executable-name', 'other-agent'],
    ['runtime-path', '/opt/other/agent'],
    ['runs-as-user', 'Runs as root.'],
    ['artifact-target', 'linux-arm64'],
    ['artifact-version', '9.9.9'],
  ])('rejects changed rendered %s before approval', (field, changed) => {
    const button = mountConsent()
    const click = vi.fn()
    button.addEventListener('click', click)
    const element = document.querySelector(`[data-ui="remote-consent.${field}"]`)
    if (element === null) throw new Error(`Fixture field is missing: ${field}`)
    element.textContent = changed
    expect(() => approveRemoteConsent(expected)).toThrow()
    expect(click).not.toHaveBeenCalled()
  })

  it('rejects changed artifact digest and an empty expected artifact set', () => {
    const button = mountConsent()
    const click = vi.fn()
    button.addEventListener('click', click)
    const digest = document.querySelector<HTMLElement>('[data-ui="remote-consent.artifact-digest"]')
    if (digest === null) throw new Error('Fixture digest is missing')
    digest.title = 'b'.repeat(64)
    expect(() => approveRemoteConsent(expected)).toThrow(/artifacts/)
    expect(() => approveRemoteConsent({ ...expected, artifacts: [] })).toThrow(/empty/)
    expect(click).not.toHaveBeenCalled()
  })

  it('accepts an absent runs-as-user notice only when expected', () => {
    const button = mountConsent()
    const notice = document.querySelector('[data-ui="remote-consent.runs-as-user"]')
    if (notice === null) throw new Error('Fixture notice is missing')
    notice.remove()
    const click = vi.fn()
    button.addEventListener('click', click)
    expect(() => approveRemoteConsent(expected)).toThrow(/notice/)
    approveRemoteConsent({ ...expected, runsAsUserNotice: null })
    expect(click).toHaveBeenCalledOnce()
  })

  it('fills an input through DOM events and invokes a generated command', async () => {
    document.body.innerHTML = '<input data-ui="fixture-input">'
    const input = document.querySelector<HTMLInputElement>('input')
    if (input === null) throw new Error('Fixture input is missing')
    const onInput = vi.fn()
    input.addEventListener('input', onInput)
    fill('[data-ui="fixture-input"]', 'value')
    expect(input.value).toBe('value')
    expect(onInput).toHaveBeenCalledOnce()
    await invokeTyped('getApplicationIdentity', [])
    expect(getApplicationIdentity).toHaveBeenCalledOnce()
  })
})
