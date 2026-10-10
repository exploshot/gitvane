import assert from 'node:assert/strict'
import { test } from 'node:test'
import { PREVIEW_SESSION_ID, startGuestSession } from './guest-session.mjs'

test('guest session serves a static page on an ephemeral loopback port', async () => {
  const guest = await startGuestSession()
  try {
    const session = JSON.parse(PREVIEW_SESSION_ID)
    assert.equal(session.generation, 1)
    assert.equal(session.identity.revision.length, 40)
    const url = new URL(guest.endpoint)
    assert.equal(url.hostname, '127.0.0.1')
    assert.ok(Number(url.port) > 0)
    assert.equal(guest.requestCount(), 0)
    const response = await fetch(guest.endpoint)
    assert.equal(response.status, 200)
    assert.match(await response.text(), /data-ui="preview-guest"/)
    assert.equal(guest.requestCount(), 1)
  } finally {
    await guest.close()
  }
})

test('guest session returns only recorded permission results', async () => {
  const guest = await startGuestSession()
  try {
    const reports = new URL('/reports', guest.endpoint)
    const camera = new URL('/report/camera', guest.endpoint)
    assert.deepEqual(await (await fetch(reports)).json(), {})
    assert.equal((await fetch(camera, { method: 'POST', body: JSON.stringify('NotAllowedError') })).status, 204)
    assert.deepEqual(await (await fetch(reports)).json(), { camera: 'NotAllowedError' })
    assert.equal(guest.requestCount(), 0)
  } finally {
    await guest.close()
  }
})

test('guest session records native permission acceptance only after an explicit receipt', async () => {
  const guest = await startGuestSession()
  try {
    const acceptance = new URL('/permission-acceptance', guest.endpoint)
    assert.equal(guest.permissionAcceptanceCount(), 0)
    assert.equal((await fetch(guest.endpoint)).status, 200)
    assert.equal(guest.permissionAcceptanceCount(), 0)
    assert.equal((await fetch(acceptance)).status, 404)
    assert.equal(guest.permissionAcceptanceCount(), 0)
    assert.equal((await fetch(acceptance, { method: 'POST' })).status, 204)
    assert.equal(guest.permissionAcceptanceCount(), 1)
  } finally {
    await guest.close()
  }
})
