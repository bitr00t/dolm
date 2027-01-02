<script lang="ts">
  import { onMount } from 'svelte';
  import {
    LANG_NAMES,
    type Api,
    type FlagRecord,
    type ModelRow,
    type Settings,
    type Status,
  } from './lib/api';
  import { copyText } from './lib/clipboard';
  import { actionFor, SHORTCUTS, type Action } from './lib/shortcuts';
  import { Translator } from './lib/translator.svelte';
  import FlagList from './lib/FlagList.svelte';
  import SettingsDialog from './lib/SettingsDialog.svelte';
  import StatusBar from './lib/StatusBar.svelte';

  let { api }: { api: Api } = $props();

  // svelte-ignore state_referenced_locally
  const t = new Translator(api, () => void refreshStatus());
  let settings = $state<Settings | null>(null);
  let models = $state<ModelRow[]>([]);
  let modelsDir = $state('');
  let status = $state<Status | null>(null);
  let notice = $state<string | null>(null);
  let settingsOpen = $state(false);
  let detectTimer: ReturnType<typeof setTimeout> | undefined;
  let targetPane: HTMLTextAreaElement;

  const ready = $derived(status?.model != null && status.loading == null);
  const percent = $derived(
    t.progress && t.progress.total > 0 ? Math.round((100 * t.progress.done) / t.progress.total) : null,
  );

  function applyTheme(theme: Settings['theme']) {
    if (theme === 'system') delete document.documentElement.dataset.theme;
    else document.documentElement.dataset.theme = theme;
  }

  async function refreshStatus() {
    status = await api.status();
  }

  function scheduleDetect() {
    clearTimeout(detectTimer);
    detectTimer = setTimeout(() => void t.detectNow(), 400);
  }

  async function run(action: Action) {
    switch (action) {
      case 'translate':
        if (ready) await t.translate();
        break;
      case 'cancel':
        await t.cancel();
        break;
      case 'swap':
        t.swap();
        break;
      case 'copy':
        if (t.target === '') return;
        try {
          const clears = settings?.['clipboard-clear-seconds'] ?? 0;
          notice =
            (await copyText(api, t.target)) && clears > 0
              ? `Translation copied. The clipboard clears in ${clears} s.`
              : 'Translation copied.';
        } catch (e) {
          notice = String(e);
        }
        break;
      case 'clear':
        await t.clear();
        break;
    }
  }

  function onKeydown(e: KeyboardEvent) {
    const action = actionFor(e);
    if (action === null || (action === 'cancel' && settingsOpen)) return;
    e.preventDefault();
    void run(action);
  }

  async function openDropped(paths: string[]) {
    if (paths.length === 0 || t.busy) return;
    if (paths.length > 1) notice = 'Only the first file was opened.';
    try {
      const file = await api.openFile(paths[0]);
      t.setSource(file.text, file.markdown);
      t.target = '';
      await t.detectNow();
    } catch (e) {
      notice = String(e);
    }
  }

  async function switchModel(id: string) {
    notice = null;
    status = status ? { ...status, model: null, loading: id, loadError: null } : status;
    try {
      await api.loadModel(id);
    } catch (e) {
      notice = `The model didn't load: ${e}`;
    }
    await refreshStatus();
  }

  // Select a flagged paragraph's translation, so it stands out.
  function showFlag(flag: FlagRecord) {
    const unit = t.unitOf(flag);
    if (unit === null) return;
    targetPane.focus();
    targetPane.setSelectionRange(unit.targetStart, unit.targetEnd);
  }

  async function importModel(id: string, onProgress: (f: number) => void) {
    models = await api.importModel(id, onProgress);
  }

  async function saveSettings(next: Settings) {
    const startup = await api.saveSettings(next);
    settings = startup.settings;
    models = startup.models;
    modelsDir = startup.modelsDir;
    t.detect = next.detect;
    applyTheme(next.theme);
  }

  // Keep the hint short-lived.
  $effect(() => {
    if (notice === null) return;
    const timer = setTimeout(() => (notice = null), 4000);
    return () => clearTimeout(timer);
  });

  onMount(() => {
    const cleanup: Array<() => void> = [];
    void (async () => {
      // Listen before asking: the start model may finish loading while
      // `startup` is on its way, and that event must not get lost. Once an
      // event is in, it's newer than whatever `startup` says.
      let heard = false;
      cleanup.push(
        await api.onModelChanged((s) => {
          heard = true;
          status = s;
        }),
      );
      const startup = await api.startup();
      settings = startup.settings;
      models = startup.models;
      modelsDir = startup.modelsDir;
      if (!heard) {
        status = startup.loading
          ? { ...startup.status, loading: startup.loading }
          : startup.status;
      }
      t.from = startup.settings.from;
      t.to = startup.settings.to;
      t.detect = startup.settings.detect;
      applyTheme(startup.settings.theme);
      if (startup.settingsError) notice = startup.settingsError;
      cleanup.push(await api.onFileDropped((paths) => void openDropped(paths)));
    })();
    return () => cleanup.forEach((f) => f());
  });
</script>

<svelte:window onkeydown={onKeydown} />

<main>
  <header class="toolbar">
    <div class="direction" role="group" aria-label="Direction">
      <select
        aria-label="Source language"
        value={t.from}
        disabled={t.busy}
        onchange={(e) => t.setDirection(e.currentTarget.value as 'de' | 'en')}
      >
        <option value="en">{LANG_NAMES.en}</option>
        <option value="de">{LANG_NAMES.de}</option>
      </select>
      <button
        class="icon"
        title="Swap languages ({SHORTCUTS.swap})"
        aria-label="Swap languages"
        disabled={t.busy}
        onclick={() => run('swap')}>⇄</button
      >
      <span class="target-lang" data-testid="target-lang">{LANG_NAMES[t.to]}</span>
      {#if t.detected}
        <span class="hint" data-testid="detected">detected {LANG_NAMES[t.detected]}</span>
      {/if}
    </div>

    <label class="toggle" title="Read the source as Markdown">
      <input type="checkbox" bind:checked={t.markdown} disabled={t.busy} />
      Markdown
    </label>

    <div class="actions">
      {#if t.busy}
        <button class="primary" onclick={() => run('cancel')} title="Cancel ({SHORTCUTS.cancel})">
          Cancel
        </button>
      {:else}
        <button
          class="primary"
          disabled={!t.canTranslate || !ready}
          onclick={() => run('translate')}
          title="Translate ({SHORTCUTS.translate})">Translate</button
        >
      {/if}
      <button
        disabled={t.target === ''}
        onclick={() => run('copy')}
        title="Copy the translation ({SHORTCUTS.copy})">Copy</button
      >
      <button onclick={() => run('clear')} title="Clear both panes ({SHORTCUTS.clear})">Clear</button>
      <button class="icon" aria-label="Settings" title="Settings" onclick={() => (settingsOpen = true)}
        >⚙</button
      >
    </div>
  </header>

  <section class="panes">
    <div class="pane">
      <textarea
        aria-label="Source text"
        placeholder="Type, paste or drop a .txt or .md file. {LANG_NAMES[t.from]} to {LANG_NAMES[
          t.to
        ]}."
        spellcheck="false"
        readonly={t.busy}
        value={t.source}
        oninput={(e) => {
          t.setSource(e.currentTarget.value);
          scheduleDetect();
        }}
      ></textarea>
    </div>
    <div class="pane">
      <textarea
        bind:this={targetPane}
        aria-label="Translation"
        placeholder={ready ? 'The translation appears here.' : 'Load a model to translate.'}
        spellcheck="false"
        readonly
        value={t.target}
      ></textarea>
      {#if t.busy && percent !== null}
        <progress max="100" value={percent} aria-label="Progress">{percent}%</progress>
      {/if}
    </div>
  </section>

  {#if t.error}
    <p class="error" role="alert">{t.error}</p>
  {/if}
  {#if t.cancelled}
    <p class="hint" data-testid="cancelled">Cancelled. The paragraphs above were finished.</p>
  {/if}
  <FlagList
    flags={t.flags}
    source={t.source}
    busy={t.busy}
    onselect={showFlag}
    onretry={settings?.glossary ? (f) => void t.retry(f) : undefined}
  />

  <StatusBar
    {status}
    {models}
    busy={t.busy}
    progress={t.progress}
    onswitch={switchModel}
    {notice}
  />
</main>

{#if settingsOpen && settings}
  <SettingsDialog
    {settings}
    {models}
    {modelsDir}
    onsave={saveSettings}
    onimport={importModel}
    oncheckglossary={(path) => api.checkGlossary(path)}
    onclose={() => (settingsOpen = false)}
  />
{/if}

<style>
  main {
    display: grid;
    grid-template-rows: auto 1fr auto auto auto auto;
    height: 100vh;
    gap: 0.5rem;
    padding: 0.75rem;
    box-sizing: border-box;
  }
  .toolbar {
    display: flex;
    align-items: center;
    gap: 1rem;
    flex-wrap: wrap;
  }
  .direction,
  .actions {
    display: flex;
    align-items: center;
    gap: 0.5rem;
  }
  .actions {
    margin-left: auto;
  }
  .target-lang {
    min-width: 5.5rem;
  }
  .panes {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 0.75rem;
    min-height: 0;
  }
  .pane {
    display: flex;
    flex-direction: column;
    min-height: 0;
    gap: 0.25rem;
  }
  textarea {
    flex: 1;
    resize: none;
    min-height: 0;
  }
  progress {
    width: 100%;
  }
</style>
