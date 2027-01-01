<script lang="ts">
  import type { FlagRecord } from './api';
  import { describeIssue } from './translator.svelte';

  let { flags, source }: { flags: FlagRecord[]; source: string } = $props();

  // The first words of the flagged paragraph, so the reader can find it.
  function excerpt(f: FlagRecord): string {
    const text = source.slice(f.start, f.end).trim().replace(/\s+/g, ' ');
    return text.length > 60 ? `${text.slice(0, 60)}…` : text;
  }
</script>

{#if flags.length > 0}
  <section class="flags" aria-label="Things to check">
    <h2>Worth a second look</h2>
    <ul>
      {#each flags as f, i (i)}
        <li>
          {#if f.wholeDocument}
            <strong>Whole document:</strong>
          {:else}
            <strong>Line {f.line}:</strong>
          {/if}
          {describeIssue(f.issue)}
          {#if !f.wholeDocument}<span class="excerpt">“{excerpt(f)}”</span>{/if}
        </li>
      {/each}
    </ul>
  </section>
{/if}

<style>
  .flags {
    max-height: 8rem;
    overflow-y: auto;
    border: 1px solid var(--warn-border);
    background: var(--warn-bg);
    border-radius: 6px;
    padding: 0.25rem 0.75rem;
  }
  h2 {
    font-size: 0.9rem;
    margin: 0.25rem 0;
  }
  ul {
    margin: 0;
    padding-left: 1.2rem;
    font-size: 0.85rem;
  }
  .excerpt {
    color: var(--muted);
  }
</style>
