<script lang="ts">
  import type { FlagRecord } from './api';
  import { describeIssue } from './translator.svelte';

  let {
    flags,
    source,
    busy = false,
    onselect = () => {},
    onretry,
  }: {
    flags: FlagRecord[];
    source: string;
    busy?: boolean;
    /// Show the flagged paragraph's translation.
    onselect?: (flag: FlagRecord) => void;
    /// Translate the paragraph again with its missed terms pinned. Left out
    /// when there's nothing to retry.
    onretry?: (flag: FlagRecord) => void;
  } = $props();

  // The first words of the flagged paragraph, so the reader can find it.
  function excerpt(f: FlagRecord): string {
    const text = source.slice(f.start, f.end).trim().replace(/\s+/g, ' ');
    return text.length > 60 ? `${text.slice(0, 60)}…` : text;
  }

  // A paragraph that misses several terms gets one retry button, on its
  // first term flag, since the retry pins all of them.
  function firstMissing(i: number): boolean {
    const f = flags[i];
    return (
      f.issue === 'term-missing' &&
      f.term !== null &&
      !flags.slice(0, i).some((g) => g.issue === 'term-missing' && g.start === f.start)
    );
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
            <button type="button" class="link" onclick={() => onselect(f)} title="Show the translation"
              >Line {f.line}:</button
            >
          {/if}
          {describeIssue(f.issue)}
          {#if f.term}
            <span class="term" data-testid="term">“{f.term.source}” → “{f.term.target}”</span>
          {/if}
          {#if !f.wholeDocument}<span class="excerpt">“{excerpt(f)}”</span>{/if}
          {#if onretry && firstMissing(i)}
            <button
              type="button"
              disabled={busy}
              onclick={() => onretry(f)}
              title="Translate this paragraph again with the missed terms put in as they are"
              >Pin terms and retry</button
            >
          {/if}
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
  .term {
    font-weight: 600;
  }
  .link {
    border: none;
    background: none;
    padding: 0;
    font: inherit;
    font-weight: 700;
    color: inherit;
    text-decoration: underline dotted;
    cursor: pointer;
  }
  li button:not(.link) {
    margin-left: 0.4rem;
    font-size: 0.8rem;
  }
</style>
