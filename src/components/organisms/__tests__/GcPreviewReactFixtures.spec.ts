import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'

const FIXTURES = resolve('src/components/organisms/__tests__/fixtures/preview')
const ADAPTER_TEST = resolve('src/components/organisms/__tests__/GcPreviewReactAdapter.spec.ts')
const REACT_PROJECT_PREFIX = 'react-'

type Manifest = { dependencies: Record<string, string>; devDependencies?: Record<string, string> }

const VARIANTS = [
  { project: 'react-next', manifest: 'package.json', tool: 'next', toolVersion: '15.5.4', reactVersion: '19.1.1' },
  { project: 'react-next', manifest: 'package.react18.json', tool: 'next', toolVersion: '14.2.33', reactVersion: '18.3.1' },
  { project: 'react-vite', manifest: 'package.json', tool: 'vite', toolVersion: '5.4.8', reactVersion: '18.3.1' },
  { project: 'react-vite', manifest: 'package.react19.json', tool: 'vite', toolVersion: '7.1.7', reactVersion: '19.1.1' },
] as const

describe('React preview fixtures', () => {
  it('keeps one project per framework', () => {
    const projects = readdirSync(FIXTURES)
      .filter((name) => name.startsWith(REACT_PROJECT_PREFIX) && statSync(resolve(FIXTURES, name)).isDirectory())
      .sort()
    expect(projects).toEqual(['react-next', 'react-vite'])
  })

  it.each(VARIANTS)('shares $project sources across $manifest', ({ project, manifest, tool, toolVersion, reactVersion }) => {
    const data = JSON.parse(readFileSync(resolve(FIXTURES, project, manifest), 'utf8')) as Manifest
    const dependencies = tool === 'next' ? data.dependencies : data.devDependencies
    expect(dependencies?.[tool]).toBe(toolVersion)
    expect(data.dependencies.react).toBe(reactVersion)
    expect(data.dependencies['react-dom']).toBe(reactVersion)
    expect(existsSync(resolve(FIXTURES, project, 'src/Counter.jsx'))).toBe(true)
  })

  it('points the adapter tests at the shared project sources', () => {
    const source = readFileSync(ADAPTER_TEST, 'utf8')
    expect(source).not.toContain('react-next-18')
    expect(source).not.toContain('react-vite-19')
    expect(source).toContain("const NEXT_COUNTER = resolve(FIXTURE_ROOT, 'react-next/src/Counter.jsx')")
    expect(source).toContain("const VITE_COUNTER = resolve(FIXTURE_ROOT, 'react-vite/src/Counter.jsx')")
  })
})
