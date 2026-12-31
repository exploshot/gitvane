import assert from 'node:assert/strict'
import { test } from 'node:test'
import { NixPackageRefusal, nixCacheSettings } from '../src/nix_package_rules.ts'

const URL = 'http://cache.example.invalid:8080'
const KEY = 'cache.example.invalid-1:QUJD+/8='

test('a Nix cache is added beside the public one only with a plain URL and its key', () => {
  assert.equal(nixCacheSettings(''), '')
  assert.equal(nixCacheSettings(`${URL} ${KEY}`),
    `\nextra-substituters = ${URL}\nextra-trusted-public-keys = ${KEY}`)
  const refused = [URL, `${URL} `, `file:///cache ${KEY}`, `http://a\nsandbox=false ${KEY}`,
    `http://a?trusted=1 ${KEY}`, `${URL} ${KEY} extra`, `${URL} a:b\nsandbox=false`]
  assert.equal(refused.length, 7)
  for (const cache of refused) assert.throws(() => nixCacheSettings(cache), NixPackageRefusal, cache)
})
