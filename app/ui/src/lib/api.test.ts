import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { afterEach, describe, expect, it } from 'vitest';
import { tauriApi } from './api';

afterEach(() => clearMocks());

describe('tauriApi', () => {
  it('calls the Rust commands by their names, with camelCase arguments', async () => {
    const calls: Array<[string, unknown]> = [];
    mockIPC((cmd, args) => {
      calls.push([cmd, args]);
      if (cmd === 'translate') return 3;
      if (cmd === 'detect_language') return 'de';
      return null;
    });
    const id = await tauriApi.translate({ text: 'Hallo', from: 'de', to: 'en', markdown: true }, () => {});
    expect(id).toBe(3);
    expect(await tauriApi.detectLanguage('Hallo Welt')).toBe('de');
    await tauriApi.cancel(3);
    await tauriApi.loadModel('hy-mt2-7b-q4_k_m');

    expect(calls.map(([cmd]) => cmd)).toEqual(['translate', 'detect_language', 'cancel', 'load_model']);
    const translateArgs = calls[0][1] as Record<string, unknown>;
    expect(translateArgs).toMatchObject({ text: 'Hallo', from: 'de', to: 'en', markdown: true });
    expect(translateArgs).toHaveProperty('onEvent');
    expect(calls[2][1]).toEqual({ job: 3 });
    expect(calls[3][1]).toEqual({ id: 'hy-mt2-7b-q4_k_m' });
  });

  it('sends a paragraph retry with its range and the entries to pin', async () => {
    const calls: Array<[string, unknown]> = [];
    mockIPC((cmd, args) => {
      calls.push([cmd, args]);
      if (cmd === 'retry_unit') return 4;
      if (cmd === 'check_glossary') return { entries: 3, skipped: 0 };
      return null;
    });
    const args = { text: 'Der Mieter.', from: 'de', to: 'en', markdown: false, start: 0, end: 11, pin: [2] } as const;
    expect(await tauriApi.retryUnit({ ...args, pin: [...args.pin] }, () => {})).toBe(4);
    expect(await tauriApi.checkGlossary('/terms.csv')).toEqual({ entries: 3, skipped: 0 });
    expect(calls[0][0]).toBe('retry_unit');
    expect(calls[0][1]).toMatchObject({ start: 0, end: 11, pin: [2], text: 'Der Mieter.' });
    expect(calls[0][1]).toHaveProperty('onEvent');
    expect(calls[1]).toEqual(['check_glossary', { path: '/terms.csv' }]);
  });
});
