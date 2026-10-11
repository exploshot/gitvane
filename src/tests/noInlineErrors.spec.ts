import { readFileSync, readdirSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { expect, it } from 'vitest'
import { parse as parseSfc } from 'vue/compiler-sfc'

const ROOT = resolve('src/components')
const ALLOWED = new Set(['GcMessages.vue', 'GcToast.vue', 'GcToastHost.vue'])
const FAILURE_NAME = /(?:error|failure|refusal|terminalMessage)/i
const INTERPOLATION = /\{\{([\s\S]*?)\}\}/g
const IDENTIFIER = /\b[A-Za-z_$][\w$]*\b/g
const FAILURE_TYPE = /\b(?:IpcError|\w*(?:Error|Failure|Refusal))\b/

function rendersFailure(template: string, script: string): boolean {
  const typed = new Set([...script.matchAll(/\b(?:const|let)\s+(\w+)\s*(?::\s*([^=\n]+)|=\s*(?:ref|computed|shallowRef)<\s*([^>\n]+)>)/g)]
    .filter(match => FAILURE_TYPE.test(match[2] ?? match[3] ?? ''))
    .map(match => match[1]))
  return [...template.matchAll(INTERPOLATION)].some(match => {
    const expression = match[1] ?? ''
    const rendered = expression.includes(' ? ') ? expression.slice(expression.indexOf(' ? ') + 3) : expression
    return [...rendered.matchAll(IDENTIFIER)].some(identifier => {
      const name = identifier[0]
      return FAILURE_NAME.test(name) || typed.has(name)
    })
  })
}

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
    if (rendersFailure(template, script)) offenders.push(path)
  }
  expect(offenders).toEqual([])
})

it('flags every inline failure interpolation in a small sample', () => {
  const samples = [
    { template: '{{ terminalMessage }}', script: '' },
    { template: '{{ cloneFailure }}', script: '' },
    { template: '{{ refusal?.detail }}', script: '' },
    { template: '{{ error.message }}', script: '' },
    { template: '{{ failure?.message ?? fallback }}', script: '' },
    { template: '{{ diagnostic }}', script: 'const diagnostic: IpcError | null = null' },
    { template: '{{ result }}', script: 'const result = ref<CloneFailure | null>(null)' },
    { template: '{{ wrapped }}', script: 'const wrapped: Ref<IpcError | null> = ref(null)' },
  ]
  expect(samples.length).toBeGreaterThan(0)
  expect(samples.filter(sample => rendersFailure(sample.template, sample.script))).toHaveLength(samples.length)
})
