import { commands } from '@/types/generated/bindings'

export interface ConsentExpectation {
  host: string
  user: string
  port: string
  stagingPath: string
  executableName: string
  runtimePath: string
  runsAsUserNotice: string | null
  artifacts: Array<{ target: string; version: string; sha256: string }>
}

function uniqueElement(selector: string): HTMLElement {
  const matches = document.querySelectorAll<HTMLElement>(selector)
  if (matches.length !== 1) throw new Error(`Expected one element for ${selector}; found ${matches.length}`)
  return matches[0]!
}

function exactText(root: Element, selector: string): string {
  const matches = root.querySelectorAll<HTMLElement>(selector)
  if (matches.length !== 1) throw new Error(`Expected one element for ${selector}; found ${matches.length}`)
  return matches[0]!.textContent?.trim() ?? ''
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
  if (expected.artifacts.length === 0) throw new Error('Expected artifacts are empty')
  if (exactText(modal, '[data-ui="remote-consent.host"]') !== expected.host
    || exactText(modal, '[data-ui="remote-consent.user"]') !== expected.user
    || exactText(modal, '[data-ui="remote-consent.port"]') !== expected.port
    || exactText(modal, '[data-ui="remote-consent.staging-path"]') !== expected.stagingPath
    || exactText(modal, '[data-ui="remote-consent.executable-name"]') !== expected.executableName
    || exactText(modal, '[data-ui="remote-consent.runtime-path"]') !== expected.runtimePath) {
    throw new Error('Remote consent destination differs from fixture')
  }
  const notices = modal.querySelectorAll<HTMLElement>('[data-ui="remote-consent.runs-as-user"]')
  if (notices.length > 1 || (notices[0]?.textContent?.trim() ?? null) !== expected.runsAsUserNotice) {
    throw new Error('Remote consent runs-as-user notice differs from fixture')
  }
  const artifacts = modal.querySelectorAll<HTMLElement>('[data-ui="remote-consent.artifact"]')
  if (artifacts.length !== expected.artifacts.length || Array.from(artifacts).some((artifact, index) => {
    const fixture = expected.artifacts[index]!
    return exactText(artifact, '[data-ui="remote-consent.artifact-target"]') !== fixture.target
      || exactText(artifact, '[data-ui="remote-consent.artifact-version"]') !== fixture.version
      || artifact.querySelectorAll<HTMLElement>('[data-ui="remote-consent.artifact-digest"]').length !== 1
      || artifact.querySelector<HTMLElement>('[data-ui="remote-consent.artifact-digest"]')?.title !== fixture.sha256
  })) {
    throw new Error('Remote consent artifacts differ from fixture')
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
