import { commands } from '@/types/generated/bindings'

export interface ConsentExpectation {
  host: string
  port: string
  stagingPath: string
  artifactSha256: string[]
}

function uniqueElement(selector: string): HTMLElement {
  const matches = document.querySelectorAll<HTMLElement>(selector)
  if (matches.length !== 1) throw new Error(`Expected one element for ${selector}; found ${matches.length}`)
  return matches[0]!
}

function exactText(selector: string): string {
  return uniqueElement(selector).textContent?.trim() ?? ''
}

export function snapshot(): string {
  return document.body.innerText
}

export function click(selector: string): void {
  const element = uniqueElement(selector)
  if (element instanceof HTMLButtonElement && element.disabled) throw new Error(`Disabled button: ${selector}`)
  element.click()
}

export function fill(selector: string, value: string): void {
  const element = uniqueElement(selector)
  if (!(element instanceof HTMLInputElement || element instanceof HTMLTextAreaElement)) {
    throw new Error(`Expected an input for ${selector}`)
  }
  element.value = value
  element.dispatchEvent(new Event('input', { bubbles: true }))
  element.dispatchEvent(new Event('change', { bubbles: true }))
}

export function approveRemoteConsent(expected: ConsentExpectation): void {
  const modal = uniqueElement('[role="alertdialog"]')
  if (!modal.querySelector('[data-ui="remote-consent.body"]')) throw new Error('Remote consent modal is absent')
  if (expected.artifactSha256.length === 0) throw new Error('Expected artifact digests are empty')
  if (exactText('[data-ui="remote-consent.host"]') !== expected.host
    || exactText('[data-ui="remote-consent.port"]') !== expected.port
    || exactText('[data-ui="remote-consent.staging-path"]') !== expected.stagingPath) {
    throw new Error('Remote consent destination differs from fixture')
  }
  const actual = Array.from(modal.querySelectorAll<HTMLElement>('[data-ui="remote-consent.artifact-digest"]'),
    element => element.title)
  if (actual.length !== expected.artifactSha256.length
    || actual.some((digest, index) => digest !== expected.artifactSha256[index])) {
    throw new Error('Remote consent artifact digests differ from fixture')
  }
  click('[data-ui="remote-consent.approve"]')
}

export async function invokeTyped<K extends keyof typeof commands>(
  name: K,
  args: Parameters<(typeof commands)[K]>,
): Promise<Awaited<ReturnType<(typeof commands)[K]>>> {
  if (!Object.prototype.hasOwnProperty.call(commands, name)) throw new Error(`Unknown IPC command: ${String(name)}`)
  const command = commands[name] as (...parameters: Parameters<(typeof commands)[K]>) => ReturnType<(typeof commands)[K]>
  return await command(...args)
}
