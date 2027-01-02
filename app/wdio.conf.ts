// End-to-end tests against the real window, driven over WebDriver.
//
// tauri-driver sits between WebdriverIO and the platform's own driver
// (WebKitWebDriver on Linux, msedgedriver on Windows) and starts the app.
// Build the app first with `npx tauri build --debug --no-bundle`; see
// e2e/README.md for the whole routine.
//
// Every run gets a throwaway settings directory. Without DOLM_E2E_MODEL it
// runs the smoke spec on the mock engine. With it, it runs the latency spec
// on that model: a model id from models.toml, found in DOLM_MODELS_DIR, or
// `mock` to try the spec itself without a GPU. DOLM_E2E_SPEC names another
// spec instead; `e2e/leak.mjs` uses that for the leak suite, and brings its
// own settings directory in DOLM_E2E_CONFIG_DIR, with the settings file
// already in it, because it looks through that directory after the app has
// gone.

import { spawn, type ChildProcess } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const exe = process.platform === 'win32' ? '.exe' : '';
const targetDir = process.env.CARGO_TARGET_DIR ?? path.join(here, '..', 'target');
const application = process.env.DOLM_APP ?? path.join(targetDir, 'debug', `dolm-app${exe}`);

const realModel = process.env.DOLM_E2E_MODEL;
const ownConfigDir = !process.env.DOLM_E2E_CONFIG_DIR;
const configDir = process.env.DOLM_E2E_CONFIG_DIR ?? mkdtempSync(path.join(tmpdir(), 'dolm-e2e-'));

// tauri-driver passes its environment on to the app.
process.env.DOLM_CONFIG_DIR = configDir;
if (realModel && realModel !== 'mock') {
  delete process.env.DOLM_ENGINE;
  // The app loads the settings model at start if its file checks out.
  if (ownConfigDir) writeFileSync(path.join(configDir, 'settings.toml'), `model = "${realModel}"\n`);
} else {
  process.env.DOLM_ENGINE = 'mock';
  process.env.DOLM_MODELS_DIR = path.join(configDir, 'models');
}

let driver: ChildProcess | undefined;

export const config: WebdriverIO.Config = {
  runner: 'local',
  hostname: '127.0.0.1',
  port: 4444,
  specs: [
    process.env.DOLM_E2E_SPEC
      ? `./e2e/${process.env.DOLM_E2E_SPEC}.e2e.ts`
      : realModel
        ? './e2e/latency.e2e.ts'
        : './e2e/smoke.e2e.ts',
  ],
  maxInstances: 1,
  capabilities: [
    {
      // tauri-driver only knows this one key.
      'tauri:options': { application },
    } as WebdriverIO.Capabilities,
  ],
  logLevel: 'warn',
  framework: 'mocha',
  reporters: ['spec'],
  mochaOpts: { ui: 'bdd', timeout: realModel ? 3_600_000 : 60_000 },

  beforeSession() {
    const args = process.env.NATIVE_DRIVER ? ['--native-driver', process.env.NATIVE_DRIVER] : [];
    driver = spawn(process.env.TAURI_DRIVER ?? 'tauri-driver', args, {
      stdio: ['ignore', 'inherit', 'inherit'],
    });
  },

  afterSession() {
    driver?.kill();
  },

  onComplete() {
    if (ownConfigDir) rmSync(configDir, { recursive: true, force: true });
  },
};
