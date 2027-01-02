// The app's part of the leak suite. `e2e/leak.mjs` runs it and does the
// checks that need the app to be gone; read that file first.
//
// This spec translates a text with the marker in it, samples the app's
// sockets while the job runs, saves the settings, and reports what it saw
// on one line that starts with `leak-check`. It asserts only that the
// translation happened and followed the glossary that leak.mjs set. Whether
// something leaked is for leak.mjs to say,
// so the same spec can run against the drill build.

import { execFileSync } from 'node:child_process';
import path from 'node:path';
import { $, browser, expect } from '@wdio/globals';
import { button, paste, translation, waitForModel } from './helpers';

const marker = process.env.DOLM_LEAK_MARKER ?? '';
const leakcheck = process.env.DOLM_LEAKCHECK ?? '';
const appName = path.basename(process.env.DOLM_APP ?? 'dolm-app');

type Sample = { unexpected: unknown[] };

/// The app's sockets right now, with WebDriver's own loopback connection
/// let through.
function sockets(): Sample {
  try {
    execFileSync(leakcheck, ['sockets', '--exe', appName, '--allow-automation'], { encoding: 'utf8' });
    return { unexpected: [] };
  } catch (e) {
    const err = e as { status?: number; stdout?: string };
    if (err.status === 1 && err.stdout) return JSON.parse(err.stdout) as Sample;
    throw e;
  }
}

describe('leak', () => {
  it('translates a marked text', async () => {
    expect(marker).toMatch(/^qz[a-z]{14}$/);
    expect(leakcheck).not.toBe('');
    await waitForModel(300_000);

    // Thirty paragraphs, so the job runs long enough to be looked at.
    const paragraph = `The tenant may terminate the lease. Reference ${marker} applies.`;
    const text = Array.from({ length: 30 }, () => paragraph).join('\n\n');
    await paste(text);
    await (await button('Translate')).click();

    const unexpected: unknown[] = [];
    let samples = 0;
    while (await (await button('Cancel')).isExisting()) {
      for (const s of sockets().unexpected) {
        if (!unexpected.some((u) => JSON.stringify(u) === JSON.stringify(s))) unexpected.push(s);
      }
      samples++;
      await browser.pause(50);
    }
    await expect(button('Translate')).toBeEnabled({ wait: 3_600_000 });
    const out = await (await translation()).getValue();
    const translated = out.toLowerCase().includes(marker);
    // leak.mjs sets a glossary that wants "Mieter" for "tenant". The term
    // gets there through the prompt or a pinned retry.
    const glossary = out.includes('Mieter');

    if (process.env.DOLM_LEAK_DRILL === 'webview') {
      await browser.execute((t: string) => localStorage.setItem('drill', t), text);
    }

    // Writing the settings file is part of a normal session.
    await (await $('button[aria-label="Settings"]')).click();
    await (await button('Save')).click();
    await expect($('dialog')).not.toBeDisplayed({ wait: 10_000 });

    console.log(`leak-check ${JSON.stringify({ translated, glossary, samples, unexpected })}`);
    expect(translated).toBe(true);
    expect(glossary).toBe(true);
    expect(samples).toBeGreaterThan(0);
  });
});
