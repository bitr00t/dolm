<script lang="ts">
  import { onMount } from 'svelte';
  import type { GlossaryInfo, ModelRow, Settings } from './api';

  let {
    settings,
    models,
    modelsDir,
    onsave,
    onimport,
    oncheckglossary,
    onclose,
  }: {
    settings: Settings;
    models: ModelRow[];
    modelsDir: string;
    onsave: (s: Settings) => Promise<void>;
    onimport: (id: string, progress: (f: number) => void) => Promise<void>;
    oncheckglossary: (path: string) => Promise<GlossaryInfo>;
    onclose: () => void;
  } = $props();

  let dialog: HTMLDialogElement;
  // svelte-ignore state_referenced_locally
  let draft = $state({
    modelsDir: settings['models-dir'] ?? '',
    gpuLayers: settings['gpu-layers']?.toString() ?? '',
    contextTokens: settings['context-tokens'],
    detect: settings.detect,
    theme: settings.theme,
    clipboardClear: settings['clipboard-clear-seconds'],
    screenCapture: settings['screen-capture'],
    glossary: settings.glossary ?? '',
    pinMissed: settings['pin-missed-terms'],
  });
  let glossaryInfo = $state<string | null>(null);

  async function checkGlossary() {
    glossaryInfo = null;
    error = null;
    try {
      const info = await oncheckglossary(draft.glossary.trim());
      const skipped = info.skipped === 1 ? '1 row skipped' : `${info.skipped} rows skipped`;
      glossaryInfo = `${info.entries} entries` + (info.skipped > 0 ? `, ${skipped}` : '');
    } catch (err) {
      error = String(err);
    }
  }
  let error = $state<string | null>(null);
  let importing = $state<{ id: string; fraction: number } | null>(null);

  const STATES: Record<ModelRow['state'], string> = {
    ready: 'ready',
    'not-imported': 'not checked yet',
    changed: 'changed since the check',
    missing: 'no file',
    unpinned: 'no hash in the manifest yet',
    broken: 'unreadable',
  };

  onMount(() => dialog.showModal());

  async function save(e: SubmitEvent) {
    e.preventDefault();
    error = null;
    const layers = draft.gpuLayers.trim();
    if (layers !== '' && !/^\d+$/.test(layers)) {
      error = 'GPU layers has to be a whole number, or empty for all of them.';
      return;
    }
    try {
      await onsave({
        ...settings,
        'models-dir': draft.modelsDir.trim() === '' ? null : draft.modelsDir.trim(),
        'gpu-layers': layers === '' ? null : Number(layers),
        'context-tokens': Number(draft.contextTokens),
        detect: draft.detect,
        theme: draft.theme,
        'clipboard-clear-seconds': Number(draft.clipboardClear),
        'screen-capture': draft.screenCapture,
        glossary: draft.glossary.trim() === '' ? null : draft.glossary.trim(),
        'pin-missed-terms': draft.pinMissed,
      });
      dialog.close();
    } catch (err) {
      error = String(err);
    }
  }

  async function check(id: string) {
    error = null;
    importing = { id, fraction: 0 };
    try {
      await onimport(id, (fraction) => (importing = { id, fraction }));
    } catch (err) {
      error = String(err);
    }
    importing = null;
  }
</script>

<dialog bind:this={dialog} onclose={onclose} aria-label="Settings">
  <form onsubmit={save}>
    <h2>Settings</h2>

    <label>
      Models folder
      <input type="text" bind:value={draft.modelsDir} placeholder={modelsDir} spellcheck="false" />
    </label>
    <p class="hint">Now: {modelsDir}</p>

    <div class="row">
      <label>
        GPU layers
        <input type="text" inputmode="numeric" bind:value={draft.gpuLayers} placeholder="all" />
      </label>
      <label>
        Context tokens
        <input type="number" min="512" max="32768" step="256" bind:value={draft.contextTokens} />
      </label>
    </div>
    <p class="hint">Engine settings apply the next time a model loads.</p>

    <label class="toggle">
      <input type="checkbox" bind:checked={draft.detect} />
      Switch the direction when the source is the other language
    </label>

    <label>
      Theme
      <select bind:value={draft.theme}>
        <option value="system">Like the system</option>
        <option value="light">Light</option>
        <option value="dark">Dark</option>
      </select>
    </label>

    <h3>Glossary</h3>
    <div class="row">
      <label class="grow">
        Glossary file (CSV or TBX)
        <input type="text" bind:value={draft.glossary} placeholder="none" spellcheck="false" />
      </label>
      <button type="button" class="end" disabled={draft.glossary.trim() === ''} onclick={checkGlossary}
        >Check</button
      >
    </div>
    {#if glossaryInfo}<p class="hint" data-testid="glossary-info">{glossaryInfo}</p>{/if}
    <label class="toggle">
      <input type="checkbox" bind:checked={draft.pinMissed} />
      Retry paragraphs that miss a term right away, with the term pinned
    </label>
    <p class="hint">
      The app reads the file for every translation and never changes it. Hy-MT2 gets the terms in its
      prompt; every model's translation gets checked for them.
    </p>

    <h3>Privacy</h3>
    <label>
      Clear a copied translation after (seconds)
      <input type="number" min="0" max="3600" step="5" bind:value={draft.clipboardClear} />
    </label>
    <p class="hint">
      Windows only, where the copy also stays out of the clipboard history and the cloud clipboard. 0 keeps
      it.
    </p>

    <label class="toggle">
      <input type="checkbox" bind:checked={draft.screenCapture} />
      Let screenshots and screen sharing see the window
    </label>
    <p class="hint">Windows and macOS. Leave it off unless you need a screenshot of the app.</p>

    <h3>Models</h3>
    <table>
      <tbody>
        {#each models as m (m.id)}
          <tr>
            <td>{m.id}</td>
            <td>{STATES[m.state]}</td>
            <td>
              {#if m.state === 'not-imported' || m.state === 'changed'}
                {#if importing?.id === m.id}
                  <progress max="1" value={importing.fraction}></progress>
                {:else}
                  <button type="button" disabled={importing !== null} onclick={() => check(m.id)}
                    >Check file</button
                  >
                {/if}
              {/if}
            </td>
          </tr>
        {/each}
      </tbody>
    </table>

    {#if error}<p class="error" role="alert">{error}</p>{/if}

    <div class="buttons">
      <button type="button" onclick={() => dialog.close()}>Close</button>
      <button type="submit" class="primary">Save</button>
    </div>
  </form>
</dialog>

<style>
  dialog {
    width: min(36rem, 90vw);
    border: 1px solid var(--border);
    border-radius: 8px;
    background: var(--bg);
    color: var(--text);
  }
  form {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 0.2rem;
  }
  label.toggle {
    flex-direction: row;
    align-items: center;
  }
  .row {
    display: flex;
    gap: 1rem;
  }
  .grow {
    flex: 1;
  }
  .end {
    align-self: flex-end;
  }
  table {
    font-size: 0.85rem;
    border-collapse: collapse;
  }
  td {
    padding: 0.15rem 0.5rem 0.15rem 0;
  }
  .buttons {
    display: flex;
    justify-content: flex-end;
    gap: 0.5rem;
  }
</style>
