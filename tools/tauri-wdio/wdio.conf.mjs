import { resolve } from 'node:path'

const binary = process.env.GITVANE_E2E_APP_BINARY
if (!binary) throw new Error('GITVANE_E2E_APP_BINARY is required')
const SINGLE_APP_INSTANCE = 1
const ELEMENT_WAIT_MS = 15000
const CONNECTION_WAIT_MS = 90000
const FLOW_TIMEOUT_MS = 120000
const MAIN_WINDOW_LABEL = 'main'
const DIAGNOSTIC_UI_LIMIT = 80
const DIAGNOSTIC_MESSAGE_LIMIT = 20
const DIAGNOSTIC_TEXT_LIMIT = 240
const DIAGNOSTIC_DETAIL_LIMIT = 1200

const tauriServiceOptions = {
  appBinaryPath: binary,
  driverProvider: 'embedded',
  captureBackendLogs: true,
}

export const config = {
  runner: 'local',
  specs: [resolve('tests/repository.e2e.mjs'), resolve('tests/preview_webrtc.e2e.mjs'), resolve('tests/preview-permissions.e2e.mjs')],
  maxInstances: SINGLE_APP_INSTANCE,
  capabilities: [{
    browserName: 'tauri',
    'tauri:options': { application: binary },
    'wdio:tauriServiceOptions': { ...tauriServiceOptions, windowLabel: MAIN_WINDOW_LABEL },
  }],
  services: [['@wdio/tauri-service', tauriServiceOptions]],
  framework: 'mocha',
  reporters: ['spec'],
  logLevel: 'warn',
  logLevels: { 'tauri-service': 'info' },
  waitforTimeout: ELEMENT_WAIT_MS,
  connectionRetryTimeout: CONNECTION_WAIT_MS,
  mochaOpts: { ui: 'bdd', timeout: FLOW_TIMEOUT_MS },
  async afterTest(test, _context, { passed }) {
    if (passed) return
    try {
      const state = await browser.execute((uiLimit, messageLimit, textLimit) => {
        const visible = element => element.getClientRects().length > 0
          && getComputedStyle(element).visibility !== 'hidden'
        const workspace = document.querySelector('[data-ui="repo.workspace"]')
        const ui = workspace === null ? [] : [...workspace.querySelectorAll('[data-ui]')]
          .filter(visible).slice(0, uiLimit).map(element => element.getAttribute('data-ui')?.slice(0, textLimit))
        const messages = [...document.querySelectorAll('[role="alert"], [role="status"]')]
          .filter(visible).slice(0, messageLimit)
          .map(element => element.textContent?.replace(/\s+/g, ' ').trim().slice(0, textLimit))
        return { workspaceVisible: workspace !== null && visible(workspace), ui, messages }
      }, DIAGNOSTIC_UI_LIMIT, DIAGNOSTIC_MESSAGE_LIMIT, DIAGNOSTIC_TEXT_LIMIT)
      console.error(`WDIO UI state ${test.title}: ${JSON.stringify(state)}`)
      await browser.execute(() => document.querySelector('[data-ui="messages.trigger"]')?.click())
      await browser.$('[data-ui="messages.panel"]').waitForDisplayed()
      const centre = await browser.execute((messageLimit, textLimit) => [...document.querySelectorAll('[data-ui="messages.item"]')]
        .slice(0, messageLimit)
        .map(element => element.textContent?.replace(/\s+/g, ' ').trim().slice(0, textLimit)), DIAGNOSTIC_MESSAGE_LIMIT, DIAGNOSTIC_DETAIL_LIMIT)
      console.error(`WDIO message centre ${test.title}: ${JSON.stringify(centre)}`)
      await browser.keys('Escape')
    } catch (error) {
      console.error(`WDIO UI state ${test.title}: ${String(error).slice(0, DIAGNOSTIC_TEXT_LIMIT)}`)
    }
  },
}
