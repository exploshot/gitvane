import { afterEach, describe, expect, it, vi } from 'vitest'

import { approveRemoteConsent, fill, invokeTyped } from '@/tests/harness/nativeMcpDriver'

const getApplicationIdentity = vi.hoisted(() => vi.fn(async () => ({ status: 'ok', data: null })))
vi.mock('@/types/generated/bindings', () => ({ commands: { getApplicationIdentity } }))

const expected = {
  host: 'fixture.example',
  port: '22',
  stagingPath: '/tmp/fixture-stage',
  artifactSha256: ['a'.repeat(64)],
}

function mountConsent(): HTMLButtonElement {
  document.body.innerHTML = `
    <div role="alertdialog">
      <div data-ui="remote-consent.body">
        <span data-ui="remote-consent.host">${expected.host}</span>
        <span data-ui="remote-consent.port">${expected.port}</span>
        <span data-ui="remote-consent.staging-path">${expected.stagingPath}</span>
        <code data-ui="remote-consent.artifact-digest" title="${expected.artifactSha256[0]}"></code>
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
  it('approves only the exact rendered destination and artifact digest', () => {
    const button = mountConsent()
    let clicks = 0
    button.addEventListener('click', () => { clicks += 1 })
    const artifacts = document.querySelectorAll('[data-ui="remote-consent.artifact-digest"]')
    expect(artifacts.length).toBeGreaterThan(0)
    approveRemoteConsent(expected)
    expect(clicks).toBe(1)
  })

  it('rejects a changed digest before approval', () => {
    const button = mountConsent()
    const click = vi.fn()
    button.addEventListener('click', click)
    expect(() => approveRemoteConsent({ ...expected, artifactSha256: ['b'.repeat(64)] })).toThrow(/digests/)
    expect(click).not.toHaveBeenCalled()
  })

  it('rejects a changed host and an empty expected artifact set', () => {
    mountConsent()
    expect(() => approveRemoteConsent({ ...expected, host: 'other.example' })).toThrow(/destination/)
    expect(() => approveRemoteConsent({ ...expected, artifactSha256: [] })).toThrow(/empty/)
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
