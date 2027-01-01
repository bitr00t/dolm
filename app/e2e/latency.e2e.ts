// Is the window still quick while a long job runs? This spec loads a real
// model, starts a ~20 page document and measures two things in the page,
// first at rest and then during the job:
//
// - key latency: from a key event's timestamp to the next frame after its
//   handler ran, for arrow keys sent into the translation pane;
// - event loop lag: how late a 50 ms timer fires.
//
// It runs only when DOLM_E2E_MODEL is set (see wdio.conf.ts) and writes
// e2e/results/latency-<time>.json. Only numbers go in there, no text.

import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { $, browser, expect } from '@wdio/globals';
import { button, paste, translation, waitForModel } from './helpers';

const here = path.dirname(fileURLToPath(import.meta.url));
const docPath = process.env.DOLM_E2E_DOC ?? path.join(here, '..', '..', 'lab', 'data', 'long-en.md');
const KEYS = 200;

type Probe = { keys: number[]; lag: number[] };

declare global {
  interface Window {
    __probe?: Probe & { stop: () => void };
  }
}

async function startProbe() {
  await browser.execute(() => {
    const probe = { keys: [] as number[], lag: [] as number[], stop: () => {} };
    const onKey = (e: KeyboardEvent) => {
      requestAnimationFrame((now) => probe.keys.push(now - e.timeStamp));
    };
    window.addEventListener('keydown', onKey, true);
    let expected = performance.now() + 50;
    const timer = setInterval(() => {
      const now = performance.now();
      probe.lag.push(Math.max(0, now - expected));
      expected = now + 50;
    }, 50);
    probe.stop = () => {
      window.removeEventListener('keydown', onKey, true);
      clearInterval(timer);
    };
    window.__probe = probe;
  });
}

async function stopProbe(): Promise<Probe> {
  return browser.execute(() => {
    const p = window.__probe!;
    p.stop();
    return { keys: p.keys, lag: p.lag };
  });
}

async function pressKeys() {
  await (await translation()).click();
  for (let i = 0; i < KEYS; i++) {
    await browser.keys(i % 2 ? 'ArrowDown' : 'ArrowUp');
  }
  // Let the last frames land.
  await browser.pause(200);
}

function summary(values: number[]) {
  const sorted = [...values].sort((a, b) => a - b);
  const at = (q: number) => sorted[Math.min(sorted.length - 1, Math.floor(q * sorted.length))] ?? null;
  const round = (v: number | null) => (v === null ? null : Math.round(v * 10) / 10);
  return { n: sorted.length, p50: round(at(0.5)), p95: round(at(0.95)), max: round(sorted.at(-1) ?? null) };
}

describe('latency', () => {
  it('stays responsive during a 20 page job', async () => {
    const text = readFileSync(docPath, 'utf8');
    await waitForModel(300_000);
    const model = await $('[data-testid="status"]').getText();

    await paste('Warm-up sentence for the model.');
    await (await button('Translate')).click();
    await expect(button('Translate')).toBeEnabled({ wait: 120_000 });

    await startProbe();
    await pressKeys();
    const idle = await stopProbe();

    await (await button('Clear')).click();
    await paste(text);
    const markdown = await $('aria/Markdown');
    if (!(await markdown.isSelected())) await markdown.click();
    await (await button('Translate')).click();
    await expect(translation()).toHaveValue(/\S/, { wait: 300_000 });
    await startProbe();
    await pressKeys();
    const busy = await stopProbe();
    const stillRunning = await (await button('Cancel')).isDisplayed();

    await expect(button('Translate')).toBeEnabled({ wait: 3_600_000 });
    const lastJob = await $('[data-testid="last-job"]').getText();

    const result = {
      when: new Date().toISOString(),
      platform: process.platform,
      model,
      documentChars: text.length,
      keysPerPhase: KEYS,
      jobStillRunningAfterKeys: stillRunning,
      idle: { keyMs: summary(idle.keys), lagMs: summary(idle.lag) },
      busy: { keyMs: summary(busy.keys), lagMs: summary(busy.lag) },
      lastJob,
    };
    const dir = path.join(here, 'results');
    mkdirSync(dir, { recursive: true });
    const file = path.join(dir, `latency-${result.when.replace(/[:.]/g, '-')}.json`);
    writeFileSync(file, JSON.stringify(result, null, 2) + '\n');
    console.log(JSON.stringify(result, null, 2));

    expect(stillRunning).toBe(true);
    expect(busy.keys.length).toBeGreaterThan(KEYS * 0.9);
  });
});
