// The smoke test: the whole way from a paste to a finished translation,
// through the real window, IPC and worker thread, on the mock engine.

import { $, browser, expect } from '@wdio/globals';
import { button, paste, source, translation, waitForModel } from './helpers';

describe('dolm', () => {
  before(async () => {
    await waitForModel();
  });

  it('translates pasted text', async () => {
    await paste('The tenant may terminate the lease.');
    await (await button('Translate')).click();
    await expect(translation()).toHaveValue(/THE TENANT MAY TERMINATE THE LEASE/, { wait: 10_000 });
    await expect(button('Translate')).toBeEnabled({ wait: 10_000 });
    await expect($('[data-testid="last-job"]')).toHaveText(/tok\/s/);
  });

  it('cancels a long job and keeps what was done', async () => {
    // About 20 paragraphs of 150 words; the mock takes 5 ms a word.
    const paragraph = Array.from({ length: 150 }, (_, i) => `word${i}`).join(' ');
    await paste(Array.from({ length: 20 }, () => paragraph).join('\n\n'));
    await (await button('Translate')).click();
    await expect(translation()).toHaveValue(/WORD1/, { wait: 10_000 });
    await (await button('Cancel')).click();
    await expect($('[data-testid="cancelled"]')).toBeDisplayed({ wait: 10_000 });
    const done = await (await translation()).getValue();
    expect(done.split('\n\n').length).toBeLessThan(20);
  });

  it('cancels with Escape', async () => {
    await (await button('Translate')).click();
    await expect(button('Cancel')).toBeDisplayed();
    await browser.keys('Escape');
    await expect($('[data-testid="cancelled"]')).toBeDisplayed({ wait: 10_000 });
  });

  it('swaps the direction and the texts', async () => {
    await (await button('Clear')).click();
    await paste('Hello');
    await (await button('Translate')).click();
    await expect(button('Translate')).toBeEnabled({ wait: 10_000 });
    await expect($('[data-testid="target-lang"]')).toHaveText('German');
    await (await $('button[aria-label="Swap languages"]')).click();
    await expect($('[data-testid="target-lang"]')).toHaveText('English');
    await expect(source()).toHaveValue(/HELLO/);
    await expect(translation()).toHaveValue('');
  });
});
