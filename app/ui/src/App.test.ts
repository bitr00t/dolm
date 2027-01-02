import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import App from './App.svelte';
import { FakeApi, LOADED, SETTINGS } from './test/fake-api';

async function start(settings = SETTINGS) {
  const api = new FakeApi();
  api.settings_ = settings;
  const user = userEvent.setup();
  render(App, { props: { api } });
  await screen.findByText('hy-mt2 7B · Q4_K_M');
  return { api, user };
}

describe('App', () => {
  it('shows the loaded model with its GPU layers and memory', async () => {
    await start();
    expect(screen.getByText('32/32 layers on Quadro RTX 4000')).toBeInTheDocument();
    expect(screen.getByText('4.60 GiB VRAM')).toBeInTheDocument();
  });

  it('translates, streams the text in and shows the speed afterwards', async () => {
    const { api, user } = await start();
    await user.type(screen.getByLabelText('Source text'), 'Hello');
    await user.click(screen.getByRole('button', { name: 'Translate' }));
    expect(screen.getByRole('button', { name: 'Cancel' })).toBeInTheDocument();
    api.emit({ kind: 'text', text: 'Hallo' });
    await waitFor(() => expect(screen.getByLabelText('Translation')).toHaveValue('Hallo'));
    api.status_ = {
      ...api.status_,
      lastJob: { units: 1, chunks: 1, retries: 0, pinned: 0, promptTokens: 9, generatedTokens: 3, tokensPerSecond: 48.2, totalMs: 900 },
    };
    api.done();
    await waitFor(() => expect(screen.getByRole('button', { name: 'Translate' })).toBeEnabled());
    expect(await screen.findByTestId('last-job')).toHaveTextContent('48.2 tok/s');
  });

  it('cancels with the button and with Escape', async () => {
    const { api, user } = await start();
    await user.type(screen.getByLabelText('Source text'), 'Hello');
    await user.click(screen.getByRole('button', { name: 'Translate' }));
    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(api.cancel).toHaveBeenCalledWith(1);
    await fireEvent.keyDown(window, { key: 'Escape' });
    expect(api.cancel).toHaveBeenCalledTimes(2);
    api.done(true);
    expect(await screen.findByTestId('cancelled')).toBeInTheDocument();
  });

  it('translates on Ctrl+Enter', async () => {
    const { api, user } = await start();
    await user.type(screen.getByLabelText('Source text'), 'Hello');
    await fireEvent.keyDown(window, { key: 'Enter', ctrlKey: true });
    expect(api.translate).toHaveBeenCalledTimes(1);
  });

  it('swaps the direction with one click', async () => {
    const { user } = await start();
    expect(screen.getByTestId('target-lang')).toHaveTextContent('German');
    await user.click(screen.getByRole('button', { name: 'Swap languages' }));
    expect(screen.getByTestId('target-lang')).toHaveTextContent('English');
    expect(screen.getByLabelText('Source language')).toHaveValue('de');
  });

  it('switches the direction when the source turns out to be German', async () => {
    const { api, user } = await start();
    api.detected = 'de';
    await user.type(screen.getByLabelText('Source text'), 'Der Mieter kann kündigen.');
    expect(await screen.findByTestId('detected', {}, { timeout: 2000 })).toHaveTextContent('German');
    expect(screen.getByTestId('target-lang')).toHaveTextContent('English');
  });

  it('clears both panes', async () => {
    const { api, user } = await start();
    await user.type(screen.getByLabelText('Source text'), 'Hello');
    await user.click(screen.getByRole('button', { name: 'Translate' }));
    api.emit({ kind: 'text', text: 'Hallo' });
    api.done();
    await user.click(screen.getByRole('button', { name: 'Clear' }));
    expect(screen.getByLabelText('Source text')).toHaveValue('');
    expect(screen.getByLabelText('Translation')).toHaveValue('');
  });

  it('opens a dropped Markdown file as the source', async () => {
    const { api } = await start();
    await waitFor(() => expect(api.dropHandler).not.toBeNull());
    api.dropHandler!(['/docs/vertrag.md']);
    await waitFor(() => expect(screen.getByLabelText('Source text')).toHaveValue('text of /docs/vertrag.md'));
    expect(screen.getByLabelText('Markdown')).toBeChecked();
  });

  it('lists the flags under the translation', async () => {
    const { api, user } = await start();
    await user.type(screen.getByLabelText('Source text'), 'It costs 30 euros.');
    await user.click(screen.getByRole('button', { name: 'Translate' }));
    api.emit({
      kind: 'done',
      cancelled: false,
      stats: { units: 1, chunks: 1, retries: 0, pinned: 0, promptTokens: 9, generatedTokens: 3, tokensPerSecond: 40, totalMs: 500 },
      flags: [{ start: 0, end: 18, line: 1, issue: 'numbers-differ', wholeDocument: false, term: null }],
      units: [{ sourceStart: 0, sourceEnd: 18, targetStart: 0, targetEnd: 0 }],
    });
    expect(await screen.findByText('Worth a second look')).toBeInTheDocument();
    expect(screen.getByText(/the numbers differ/)).toBeInTheDocument();
  });

  it('names a missed glossary term and retries just that paragraph with it pinned', async () => {
    const { api, user } = await start({ ...SETTINGS, glossary: '/terms.csv' });
    const source = 'Der Mieter zahlt.\n\nDer Mieter kündigt.';
    await user.type(screen.getByLabelText('Source text'), source.replace(/\n/g, '{Enter}'));
    await user.click(screen.getByRole('button', { name: 'Translate' }));
    api.emit({ kind: 'text', text: 'The lessee pays.\n\n' });
    api.emit({ kind: 'text', text: 'The tenant gives notice.' });
    api.done(
      false,
      [
        {
          start: 19,
          end: 38,
          line: 3,
          issue: 'term-missing',
          wholeDocument: false,
          term: { entry: 0, source: 'Mieter', target: 'lessee' },
        },
      ],
      [
        { sourceStart: 0, sourceEnd: 17, targetStart: 0, targetEnd: 16 },
        { sourceStart: 19, sourceEnd: 38, targetStart: 18, targetEnd: 42 },
      ],
    );
    expect(await screen.findByText(/a glossary term is missing/)).toBeInTheDocument();
    expect(screen.getByTestId('term')).toHaveTextContent('“Mieter” → “lessee”');

    await user.click(screen.getByRole('button', { name: 'Line 3:' }));
    const target = screen.getByLabelText('Translation') as HTMLTextAreaElement;
    expect([target.selectionStart, target.selectionEnd]).toEqual([18, 42]);

    await user.click(screen.getByRole('button', { name: 'Pin terms and retry' }));
    expect(api.retryUnit).toHaveBeenCalledWith(
      expect.objectContaining({ text: source, start: 19, end: 38, pin: [0] }),
      expect.any(Function),
    );
    api.emit({ kind: 'text', text: 'The lessee gives notice.' });
    api.done();
    await waitFor(() => expect(target).toHaveValue('The lessee pays.\n\nThe lessee gives notice.'));
    expect(screen.queryByText('Worth a second look')).not.toBeInTheDocument();
  });

  it('offers no retry without a glossary', async () => {
    const { api, user } = await start();
    await user.type(screen.getByLabelText('Source text'), 'Der Mieter kündigt.');
    await user.click(screen.getByRole('button', { name: 'Translate' }));
    api.done(
      false,
      [
        {
          start: 0,
          end: 19,
          line: 1,
          issue: 'term-missing',
          wholeDocument: false,
          term: { entry: 0, source: 'Mieter', target: 'lessee' },
        },
      ],
      [{ sourceStart: 0, sourceEnd: 19, targetStart: 0, targetEnd: 0 }],
    );
    expect(await screen.findByText(/a glossary term is missing/)).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Pin terms and retry' })).not.toBeInTheDocument();
  });

  it('checks and saves a glossary', async () => {
    const { api, user } = await start();
    await user.click(screen.getByRole('button', { name: 'Settings' }));
    await user.type(screen.getByLabelText('Glossary file (CSV or TBX)'), '/terms.csv');
    await user.click(screen.getByRole('button', { name: 'Check' }));
    expect(api.checkGlossary).toHaveBeenCalledWith('/terms.csv');
    expect(await screen.findByTestId('glossary-info')).toHaveTextContent('12 entries, 1 row skipped');
    await user.click(screen.getByLabelText(/Retry paragraphs that miss a term/));
    await user.click(screen.getByRole('button', { name: 'Save' }));
    expect(api.saveSettings).toHaveBeenCalledWith({
      ...SETTINGS,
      glossary: '/terms.csv',
      'pin-missed-terms': true,
    });
  });

  it('copies through the app where it can, and says when the clipboard clears', async () => {
    const { api, user } = await start();
    await user.type(screen.getByLabelText('Source text'), 'Hello');
    await user.click(screen.getByRole('button', { name: 'Translate' }));
    api.emit({ kind: 'text', text: 'Hallo' });
    api.done();
    await waitFor(() => expect(screen.getByRole('button', { name: 'Translate' })).toBeEnabled());
    await navigator.clipboard.writeText('before');
    await user.click(screen.getByRole('button', { name: 'Copy' }));
    expect(api.copyText).toHaveBeenCalledWith('Hallo');
    expect(await screen.findByText('Translation copied. The clipboard clears in 30 s.')).toBeInTheDocument();
    expect(await navigator.clipboard.readText()).toBe('before');
  });

  it('falls back to the webview where the app cannot copy privately', async () => {
    const { api, user } = await start();
    api.private_ = false;
    await user.type(screen.getByLabelText('Source text'), 'Hello');
    await user.click(screen.getByRole('button', { name: 'Translate' }));
    api.emit({ kind: 'text', text: 'Hallo' });
    api.done();
    await waitFor(() => expect(screen.getByRole('button', { name: 'Translate' })).toBeEnabled());
    await user.click(screen.getByRole('button', { name: 'Copy' }));
    expect(await screen.findByText('Translation copied.')).toBeInTheDocument();
    expect(await navigator.clipboard.readText()).toBe('Hallo');
  });

  it('saves the privacy settings', async () => {
    const { api, user } = await start();
    await user.click(screen.getByRole('button', { name: 'Settings' }));
    await user.clear(screen.getByLabelText('Clear a copied translation after (seconds)'));
    await user.type(screen.getByLabelText('Clear a copied translation after (seconds)'), '0');
    await user.click(screen.getByLabelText('Let screenshots and screen sharing see the window'));
    await user.click(screen.getByRole('button', { name: 'Save' }));
    expect(api.saveSettings).toHaveBeenCalledWith({
      ...SETTINGS,
      'clipboard-clear-seconds': 0,
      'screen-capture': true,
    });
  });

  it('switches the model only on an explicit Load', async () => {
    const { api, user } = await start();
    await user.selectOptions(screen.getByLabelText('Model'), 'hy-mt2-7b-q6_k');
    expect(api.loadModel).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: 'Load' }));
    expect(api.loadModel).toHaveBeenCalledWith('hy-mt2-7b-q6_k');
  });

  it('saves settings and applies the theme', async () => {
    const { api, user } = await start();
    await user.click(screen.getByRole('button', { name: 'Settings' }));
    await user.selectOptions(screen.getByLabelText('Theme'), 'dark');
    await user.clear(screen.getByLabelText('GPU layers'));
    await user.type(screen.getByLabelText('GPU layers'), '28');
    await user.click(screen.getByRole('button', { name: 'Save' }));
    expect(api.saveSettings).toHaveBeenCalledWith({ ...SETTINGS, theme: 'dark', 'gpu-layers': 28 });
    expect(document.documentElement.dataset.theme).toBe('dark');
  });

  it('refuses GPU layers that are not a number', async () => {
    const { api, user } = await start();
    await user.click(screen.getByRole('button', { name: 'Settings' }));
    await user.type(screen.getByLabelText('GPU layers'), 'many');
    await user.click(screen.getByRole('button', { name: 'Save' }));
    expect(api.saveSettings).not.toHaveBeenCalled();
    expect(screen.getByRole('alert')).toHaveTextContent('whole number');
  });

  it('checks a model file that has not been imported', async () => {
    const { api, user } = await start();
    await user.click(screen.getByRole('button', { name: 'Settings' }));
    await user.click(screen.getByRole('button', { name: 'Check file' }));
    expect(api.importModel).toHaveBeenCalledWith('translategemma-4b-q8_0', expect.any(Function));
  });

  it('keeps a model event that arrives while startup is still on its way', async () => {
    const api = new FakeApi();
    api.status_ = { ...api.status_, model: null, loading: 'hy-mt2-7b-q4_k_m' };
    const slow = api.startup.getMockImplementation()!;
    api.startup.mockImplementationOnce(async () => {
      const answer = await slow();
      api.modelHandler!(LOADED);
      return answer;
    });
    render(App, { props: { api } });
    expect(await screen.findByText('hy-mt2 7B · Q4_K_M')).toBeInTheDocument();
  });
});

