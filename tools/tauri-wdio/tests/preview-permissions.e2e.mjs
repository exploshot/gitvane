import assert from 'node:assert/strict'

const sessionId = process.env.GITVANE_E2E_PREVIEW_SESSION_ID
const endpoint = process.env.GITVANE_E2E_PREVIEW_ENDPOINT
if (!sessionId || !endpoint) throw new Error('A live preview session and endpoint are required')

const PREVIEW_VIEWPORT_FRACTION = 0.5
const PREVIEW_OWNER = 1
const GEOLOCATION_DENIED_CODE = 1
const PERMISSION_NAMES = ['camera', 'microphone', 'geolocation', 'notification']
const EXPECTED_PERMISSION_COUNT = 4
const HTTP_NO_CONTENT = 204
const REPORTS_PATH = '/reports'
const PERMISSION_ACCEPTANCE_PATH = '/permission-acceptance'
const OPEN_DRIVER_COMMAND = 'open_preview_wdio_driver'

describe('preview child permission requests', () => {
  it('denies all four permissions in the preview child', async () => {
    assert.equal(PERMISSION_NAMES.length, EXPECTED_PERMISSION_COUNT)
    const driverLabel = await browser.execute((command) => window.__TAURI_INTERNALS__.invoke(command), OPEN_DRIVER_COMMAND)
    await browser.switchToWindow(driverLabel)
    let opened = false
    try {
      await browser.execute(async (id, fraction, owner) => {
        const invoke = window.__TAURI_INTERNALS__.invoke
        await invoke('set_preview_viewport', {
          sessionId: id,
          owner,
          bounds: {
            x: 0,
            y: 0,
            width: window.innerWidth * fraction,
            height: window.innerHeight * fraction,
          },
        })
        await invoke('open_preview_webview', { sessionId: id, owner, changedPaths: [] })
      }, sessionId, PREVIEW_VIEWPORT_FRACTION, PREVIEW_OWNER)
      opened = true
      let reports
      await browser.waitUntil(async () => {
        const response = await fetch(new URL(REPORTS_PATH, endpoint))
        assert.equal(response.ok, true)
        reports = await response.json()
        return Object.keys(reports).length >= PERMISSION_NAMES.length
      })
      const completed = new Set(Object.keys(reports))
      assert.equal(completed.size, PERMISSION_NAMES.length)
      assert.deepEqual([...completed].sort(), [...PERMISSION_NAMES].sort())
      assert.equal(reports.camera, 'NotAllowedError')
      assert.equal(reports.microphone, 'NotAllowedError')
      assert.equal(reports.geolocation, GEOLOCATION_DENIED_CODE)
      assert.equal(reports.notification, 'denied')
      const acceptance = await fetch(new URL(PERMISSION_ACCEPTANCE_PATH, endpoint), { method: 'POST' })
      assert.equal(acceptance.status, HTTP_NO_CONTENT)
    } finally {
      if (opened) {
        await browser.execute((id, owner) => window.__TAURI_INTERNALS__.invoke('close_preview_webview', {
          sessionId: id,
          owner,
        }), sessionId, PREVIEW_OWNER)
      }
    }
  })
})
