<script lang="ts">
  import type { ModelRow, Status } from './api';
  import { gib, seconds } from './format';

  let {
    status,
    models,
    busy,
    progress,
    notice,
    onswitch,
  }: {
    status: Status | null;
    models: ModelRow[];
    busy: boolean;
    progress: { done: number; total: number } | null;
    notice: string | null;
    onswitch: (id: string) => void;
  } = $props();

  let choice = $state('');
  const loaded = $derived(status?.model?.id ?? '');
  const ready = $derived(models.filter((m) => m.state === 'ready'));

  // Follow the loaded model until the user picks another one.
  $effect(() => {
    if (loaded !== '') choice = loaded;
  });

  const gpu = $derived.by(() => {
    const m = status?.model;
    if (!m || m.gpuLayers == null || m.layers == null) return null;
    return m.gpu ? `${m.gpuLayers}/${m.layers} layers on ${m.gpu}` : 'CPU only';
  });
</script>

<footer class="status" aria-label="Model status">
  <div class="model">
    <select aria-label="Model" bind:value={choice} disabled={busy || status?.loading != null}>
      {#if ready.length === 0}
        <option value="">No model ready</option>
      {/if}
      {#each ready as m (m.id)}
        <option value={m.id}>{m.id}</option>
      {/each}
    </select>
    <button
      disabled={busy || choice === '' || choice === loaded || status?.loading != null}
      onclick={() => onswitch(choice)}>Load</button
    >
  </div>

  <div class="facts" data-testid="status">
    {#if status?.loading}
      <span>Loading {status.loading}…</span>
    {:else if status?.model}
      <span>{status.model.name} · {status.model.quant}</span>
      {#if gpu}<span>{gpu}</span>{/if}
      {#if status.model.vramBytes != null}<span>{gib(status.model.vramBytes)} VRAM</span>{/if}
      {#if status.model.loadMs > 0}<span>loaded in {seconds(status.model.loadMs)}</span>{/if}
    {:else if status?.loadError}
      <span class="error">{status.loadError}</span>
    {:else}
      <span>No model loaded</span>
    {/if}
    {#if busy && progress}
      <span>{progress.done}/{progress.total} chunks</span>
    {:else if status?.lastJob}
      <span data-testid="last-job">
        last job: {status.lastJob.tokensPerSecond != null
          ? `${status.lastJob.tokensPerSecond.toFixed(1)} tok/s, `
          : ''}{seconds(status.lastJob.totalMs)}
      </span>
    {/if}
  </div>

  {#if notice}
    <span class="notice" role="status">{notice}</span>
  {/if}
</footer>

<style>
  .status {
    display: flex;
    align-items: center;
    gap: 1rem;
    flex-wrap: wrap;
    font-size: 0.85rem;
    color: var(--muted);
    border-top: 1px solid var(--border);
    padding-top: 0.5rem;
  }
  .model {
    display: flex;
    gap: 0.5rem;
  }
  .facts {
    display: flex;
    gap: 1rem;
    flex-wrap: wrap;
  }
  .notice {
    margin-left: auto;
    color: var(--text);
  }
</style>
