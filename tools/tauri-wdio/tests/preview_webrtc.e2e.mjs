import assert from 'node:assert/strict'
import { once } from 'node:events'
import { createServer } from 'node:http'

const LOOPBACK_HOST = '127.0.0.1'
const ASSIGNED_PORT = 0
const HTTP_OK = 200
const HTTP_NO_CONTENT = 204
const HTTP_NOT_FOUND = 404
const EXPECTED_REPORTS = 2
const BLOCKED_ERROR_NAME = 'SecurityError'
const BLOCKED_ERROR_MESSAGE = 'GitVane preview blocks WebRTC'
const PEER_CONSTRUCTORS = ['RTCPeerConnection', 'webkitRTCPeerConnection']
const REQUIRED_PEER_CONSTRUCTOR = 'RTCPeerConnection'
const TOP_FRAME = 'top'
const CHILD_FRAME = 'frame'
const TOP_PATH = '/'
const FRAME_PATH = '/frame'
const REPORT_PATH_PREFIX = '/report/'
const OPEN_FIXTURE_COMMAND = 'open_preview_webrtc_fixture'
const CLOSE_FIXTURE_COMMAND = 'close_preview_webrtc_fixture'
const OPEN_DRIVER_COMMAND = 'open_preview_wdio_driver'
const MAIN_WINDOW_LABEL = 'main'

function page(frame) {
  const iframe = frame === TOP_FRAME ? `<iframe src="${FRAME_PATH}"></iframe>` : ''
  return `<!doctype html><body><script>
    const names = ${JSON.stringify(PEER_CONSTRUCTORS)}
    const probe = (name) => {
      const Constructor = globalThis[name]
      let peer
      try {
        peer = new Constructor({ iceServers: [] })
      } catch (error) {
        return {
          type: typeof Constructor,
          error: {
            name: error.name,
            message: error.message,
            isDomException: error instanceof DOMException
          }
        }
      }
      peer?.close?.()
      return { type: typeof Constructor, error: null }
    }
    const before = Object.fromEntries(names.map((name) => [name, probe(name)]))
    for (const name of names) {
      try { globalThis[name] = function FakePeerConnection() {} } catch {}
    }
    const after = Object.fromEntries(names.map((name) => [name, probe(name)]))
    const result = { before, after }
    fetch('${REPORT_PATH_PREFIX}${frame}', { method: 'POST', body: JSON.stringify(result) })
  </script>${iframe}</body>`
}

async function mainWebviewProbe() {
  return browser.execute((names, blockedName, blockedMessage) =>
    Object.fromEntries(names.map((name) => {
      const Constructor = globalThis[name]
      if (typeof Constructor !== 'function') {
        return [name, { type: typeof Constructor, blocked: false }]
      }
      let peer
      try {
        peer = new Constructor({ iceServers: [] })
      } catch (error) {
        return [name, {
          type: typeof Constructor,
          blocked: error instanceof DOMException
            && error.name === blockedName && error.message === blockedMessage,
        }]
      }
      peer?.close?.()
      return [name, { type: typeof Constructor, blocked: false }]
    })), PEER_CONSTRUCTORS, BLOCKED_ERROR_NAME, BLOCKED_ERROR_MESSAGE)
}

describe('preview webview WebRTC isolation', () => {
  it('blocks peer connections before page scripts run in the top frame and iframe', async () => {
    const mainBefore = await mainWebviewProbe()
    const driverLabel = await browser.execute((command) => window.__TAURI_INTERNALS__.invoke(command), OPEN_DRIVER_COMMAND)
    await browser.switchToWindow(driverLabel)
    const reports = new Map()
    const server = createServer((request, response) => {
      if (request.url === TOP_PATH) {
        response.writeHead(HTTP_OK, { 'Content-Type': 'text/html' })
        response.end(page(TOP_FRAME))
        return
      }
      if (request.url === FRAME_PATH) {
        response.writeHead(HTTP_OK, { 'Content-Type': 'text/html' })
        response.end(page(CHILD_FRAME))
        return
      }
      if (request.url === `${REPORT_PATH_PREFIX}${TOP_FRAME}`
        || request.url === `${REPORT_PATH_PREFIX}${CHILD_FRAME}`) {
        let body = ''
        request.on('data', (chunk) => { body += chunk })
        request.on('end', () => {
          reports.set(request.url.slice(REPORT_PATH_PREFIX.length), JSON.parse(body))
          response.writeHead(HTTP_NO_CONTENT)
          response.end()
        })
        return
      }
      response.writeHead(HTTP_NOT_FOUND)
      response.end()
    })
    let label
    try {
      server.listen(ASSIGNED_PORT, LOOPBACK_HOST)
      await once(server, 'listening')
      const address = server.address()
      assert.ok(address !== null && typeof address !== 'string')
      assert.ok(Object.hasOwn(mainBefore, REQUIRED_PEER_CONSTRUCTOR))
      assert.equal(Object.keys(mainBefore).length, PEER_CONSTRUCTORS.length)
      for (const result of Object.values(mainBefore)) {
        assert.equal(result.blocked, false)
      }
      const driverBefore = await mainWebviewProbe()
      assert.deepEqual(driverBefore, mainBefore)
      label = await browser.execute((url, command) => window.__TAURI_INTERNALS__.invoke(command, { url }),
        `http://${LOOPBACK_HOST}:${address.port}${TOP_PATH}`, OPEN_FIXTURE_COMMAND)
      await browser.waitUntil(async () => reports.size === EXPECTED_REPORTS)
      assert.equal(reports.size, EXPECTED_REPORTS)
      assert.deepEqual([...reports.keys()].sort(), [CHILD_FRAME, TOP_FRAME])
      for (const result of reports.values()) {
        for (const phase of [result.before, result.after]) {
          assert.ok(Object.hasOwn(phase, REQUIRED_PEER_CONSTRUCTOR))
          assert.equal(Object.keys(phase).length, PEER_CONSTRUCTORS.length)
          assert.deepEqual(Object.keys(phase).sort(), PEER_CONSTRUCTORS)
          for (const probe of Object.values(phase)) {
            assert.deepEqual(probe, {
              type: 'function',
              error: {
                name: BLOCKED_ERROR_NAME,
                message: BLOCKED_ERROR_MESSAGE,
                isDomException: true,
              },
            })
          }
        }
      }
      const driverAfter = await mainWebviewProbe()
      assert.deepEqual(driverAfter, driverBefore)
    } finally {
      if (label !== undefined) {
        await browser.execute((command, fixtureLabel) =>
          window.__TAURI_INTERNALS__.invoke(command, { label: fixtureLabel }),
        CLOSE_FIXTURE_COMMAND, label)
        await browser.waitUntil(async () => (await browser.getWindowHandles()).includes(MAIN_WINDOW_LABEL))
        await browser.switchToWindow(MAIN_WINDOW_LABEL)
        assert.deepEqual(await mainWebviewProbe(), mainBefore)
      }
      if (server.listening) {
        await new Promise((resolveClose, rejectClose) => server.close((error) => {
          if (error) rejectClose(error)
          else resolveClose()
        }))
      }
    }
  })
})
