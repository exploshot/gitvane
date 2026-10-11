import { readFileSync, readdirSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { expect, it } from 'vitest'
import { parse as parseSfc } from 'vue/compiler-sfc'

const ROOT = resolve('src/components')
const ALLOWED = new Set(['GcMessages.vue', 'GcToast.vue', 'GcToastHost.vue'])

function componentFiles(directory: string): string[] {
  return readdirSync(directory, { withFileTypes: true }).flatMap(entry => {
    if (entry.name === '__tests__') return []
    const path = join(directory, entry.name)
    if (entry.isDirectory()) return componentFiles(path)
    return entry.name.endsWith('.vue') && !/\.(?:spec|test)\.vue$/.test(entry.name) ? [path] : []
  })
}

it('keeps errors in the message centre and toast host', () => {
  const files = componentFiles(ROOT)
  const expectedPopulation = Object.keys(import.meta.glob('../components/**/*.vue')).length
  expect(expectedPopulation).toBeGreaterThan(0)
  expect(files.length).toBeGreaterThanOrEqual(expectedPopulation)
  const offenders: string[] = []
  for (const path of files) {
    const { descriptor, errors } = parseSfc(readFileSync(path, 'utf8'))
    expect(errors).toHaveLength(0)
    const template = descriptor.template?.content ?? ''
    const script = `${descriptor.script?.content ?? ''}\n${descriptor.scriptSetup?.content ?? ''}`
    if (ALLOWED.has(path.split('/').at(-1) ?? '')) continue
    if (/\brole\s*=\s*["']alert["']|:role\s*=\s*"[^"]*'alert'/.test(template)) offenders.push(path)
    if (/\{\{[^}]*\b(?:\w*[Ee]rror|failure|refusal)\??\.(?:code|message|detail)\b[^}]*\}\}/.test(template)) offenders.push(path)
    const typedErrors = [...script.matchAll(/\b(?:const|let)\s+(\w+)\s*(?::\s*IpcError\b|=\s*(?:ref|computed|shallowRef)<IpcError\b)/g)]
    for (const match of typedErrors) {
      const name = match[1]
      if (name === undefined) continue
      if (new RegExp(`\\{\\{[^}]*\\b${name}\\??\\.(?:code|message|detail)\\b[^}]*\\}\\}`).test(template)) offenders.push(path)
    }
  }
  expect(offenders).toEqual([])
})
