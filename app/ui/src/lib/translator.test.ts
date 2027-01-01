import { describe, expect, it } from 'vitest';
import { FakeApi } from '../test/fake-api';
import { Translator } from './translator.svelte';

function setup() {
  const api = new FakeApi();
  return { api, t: new Translator(api) };
}

describe('Translator', () => {
  it('streams the translation into the target and ends with the stats', async () => {
    const { api, t } = setup();
    t.setSource('The tenant may terminate the lease.');
    await t.translate();
    expect(api.translate).toHaveBeenCalledWith(
      { text: 'The tenant may terminate the lease.', from: 'en', to: 'de', markdown: false },
      expect.any(Function),
    );
    expect(t.busy).toBe(true);
    api.emit({ kind: 'text', text: 'Der Mieter ' });
    api.emit({ kind: 'progress', done: 1, total: 2 });
    api.emit({ kind: 'text', text: 'kann kündigen.' });
    expect(t.target).toBe('Der Mieter kann kündigen.');
    expect(t.progress).toEqual({ done: 1, total: 2 });
    api.done();
    expect(t.busy).toBe(false);
    expect(t.stats?.tokensPerSecond).toBe(48.2);
  });

  it('tells the app when a job has ended, however it ended', async () => {
    const api = new FakeApi();
    let finished = 0;
    const t = new Translator(api, () => finished++);
    t.setSource('Text');
    await t.translate();
    api.done();
    await t.translate();
    api.emit({ kind: 'failed', message: 'out of memory' });
    expect(finished).toBe(2);
  });

  it('does nothing for an empty source', async () => {
    const { api, t } = setup();
    t.setSource('   ');
    await t.translate();
    expect(api.translate).not.toHaveBeenCalled();
  });

  it('cancels a running job by its id', async () => {
    const { api, t } = setup();
    t.setSource('Text');
    await t.translate();
    await t.cancel();
    expect(api.cancel).toHaveBeenCalledWith(1);
    api.done(true);
    expect(t.cancelled).toBe(true);
    expect(t.busy).toBe(false);
  });

  it('cancels a job whose id has not arrived yet', async () => {
    const { api, t } = setup();
    let resolve!: (id: number) => void;
    api.translate.mockImplementationOnce(async (_a, onEvent) => {
      api.sinks.push(onEvent);
      return new Promise<number>((r) => (resolve = r));
    });
    t.setSource('Text');
    const started = t.translate();
    await t.cancel();
    expect(api.cancel).not.toHaveBeenCalled();
    resolve(7);
    await started;
    expect(api.cancel).toHaveBeenCalledWith(7);
  });

  it('shows a failure and lets the next job start', async () => {
    const { api, t } = setup();
    t.setSource('Text');
    await t.translate();
    api.emit({ kind: 'failed', message: 'no model is loaded' });
    expect(t.error).toBe('no model is loaded');
    expect(t.busy).toBe(false);
    await t.translate();
    expect(t.error).toBeNull();
  });

  it('ignores events from an older job', async () => {
    const { api, t } = setup();
    t.setSource('Text');
    await t.translate();
    const old = api.sinks[0];
    api.done();
    await t.translate();
    old({ kind: 'text', text: 'stale' });
    expect(t.target).toBe('');
  });

  it('swaps the direction and moves a finished translation over', async () => {
    const { api, t } = setup();
    t.setSource('Hello');
    await t.translate();
    api.emit({ kind: 'text', text: 'Hallo' });
    api.done();
    t.swap();
    expect([t.from, t.to]).toEqual(['de', 'en']);
    expect(t.source).toBe('Hallo');
    expect(t.target).toBe('');
  });

  it('follows the detected language until the user picks a direction', async () => {
    const { api, t } = setup();
    api.detected = 'de';
    t.setSource('Der Mieter kann den Vertrag kündigen.');
    await t.detectNow();
    expect([t.from, t.to]).toEqual(['de', 'en']);
    expect(t.detected).toBe('de');

    t.swap();
    api.detected = 'de';
    await t.detectNow();
    expect(t.from).toBe('en');

    // Clearing hands the direction back to detection.
    await t.clear();
    t.setSource('Der Mieter kann den Vertrag kündigen.');
    await t.detectNow();
    expect(t.from).toBe('de');
  });

  it('leaves the direction alone when detection is off or unsure', async () => {
    const { api, t } = setup();
    t.setSource('Der Mieter kann kündigen.');
    api.detected = null;
    await t.detectNow();
    expect(t.from).toBe('en');
    t.detect = false;
    api.detected = 'de';
    await t.detectNow();
    expect(t.from).toBe('en');
    expect(api.detectLanguage).toHaveBeenCalledTimes(1);
  });
});
