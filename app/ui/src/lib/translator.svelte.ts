// The state of the two panes and the job between them. No DOM in here, so
// the tests can drive it directly.

import { other, type Api, type FlagRecord, type JobEvent, type JobStats, type Lang } from './api';

export class Translator {
  source = $state('');
  target = $state('');
  from = $state<Lang>('en');
  to = $state<Lang>('de');
  markdown = $state(false);
  /// Switch the direction when the source is clearly the other language.
  detect = $state(true);
  /// The language detection last switched to, for the hint next to it.
  detected = $state<Lang | null>(null);

  busy = $state(false);
  progress = $state<{ done: number; total: number } | null>(null);
  stats = $state<JobStats | null>(null);
  flags = $state<FlagRecord[]>([]);
  error = $state<string | null>(null);
  cancelled = $state(false);

  // The running job's id, once the backend has said it.
  private job: number | null = null;
  private cancelWanted = false;
  // Counts jobs, so events from an old job can't land in a new one.
  private seq = 0;
  // The direction was set by hand, so detection leaves it alone until the
  // panes are cleared.
  private pinned = false;

  /// `onFinished` runs after every job, however it ended. The app uses it
  /// to fetch the new status with the job's speed.
  constructor(
    private readonly api: Api,
    private readonly onFinished: () => void = () => {},
  ) {}

  get canTranslate(): boolean {
    return !this.busy && this.source.trim() !== '';
  }

  setSource(text: string, markdown?: boolean) {
    this.source = text;
    if (markdown !== undefined) this.markdown = markdown;
  }

  /// Ask the backend which language the source is in, and follow it.
  async detectNow() {
    if (!this.detect || this.pinned || this.busy || this.source.trim() === '') return;
    const text = this.source;
    const lang = await this.api.detectLanguage(text);
    // The text may have changed while we waited.
    if (lang === null || text !== this.source || this.pinned || this.busy) return;
    if (lang !== this.from) {
      this.from = lang;
      this.to = other(lang);
      this.detected = lang;
    }
  }

  /// Flip the direction. A finished translation becomes the new source.
  swap() {
    if (this.busy) return;
    [this.from, this.to] = [this.to, this.from];
    if (this.target.trim() !== '') {
      this.source = this.target;
      this.target = '';
      this.flags = [];
      this.stats = null;
    }
    this.pinned = true;
    this.detected = null;
  }

  setDirection(from: Lang) {
    if (this.busy || from === this.from) return;
    this.from = from;
    this.to = other(from);
    this.pinned = true;
    this.detected = null;
  }

  async clear() {
    if (this.busy) await this.cancel();
    this.source = '';
    this.target = '';
    this.flags = [];
    this.stats = null;
    this.error = null;
    this.progress = null;
    this.cancelled = false;
    this.pinned = false;
    this.detected = null;
  }

  async translate() {
    if (!this.canTranslate) return;
    const seq = ++this.seq;
    this.busy = true;
    this.target = '';
    this.flags = [];
    this.stats = null;
    this.error = null;
    this.progress = null;
    this.cancelled = false;
    this.cancelWanted = false;
    try {
      const id = await this.api.translate(
        { text: this.source, from: this.from, to: this.to, markdown: this.markdown },
        (event) => {
          if (seq === this.seq) this.onEvent(event);
        },
      );
      if (seq !== this.seq || !this.busy) return;
      this.job = id;
      if (this.cancelWanted) await this.api.cancel(id);
    } catch (e) {
      if (seq === this.seq) {
        this.error = String(e);
        this.busy = false;
      }
    }
  }

  async cancel() {
    if (!this.busy) return;
    if (this.job === null) {
      // The backend hasn't told us the id yet; cancel as soon as it does.
      this.cancelWanted = true;
      return;
    }
    await this.api.cancel(this.job);
  }

  private onEvent(event: JobEvent) {
    switch (event.kind) {
      case 'text':
        this.target += event.text;
        break;
      case 'progress':
        this.progress = { done: event.done, total: event.total };
        break;
      case 'done':
        this.stats = event.stats;
        this.flags = event.flags;
        this.cancelled = event.cancelled;
        this.finish();
        break;
      case 'failed':
        this.error = event.message;
        this.finish();
        break;
    }
  }

  private finish() {
    this.busy = false;
    this.job = null;
    this.onFinished();
  }
}

/// What a flag means, in a few words for the list under the translation.
export function describeIssue(issue: string): string {
  switch (issue) {
    case 'placeholder-lost':
      return 'a protected part (URL, address, code) went missing';
    case 'placeholder-duplicated':
      return 'a protected part came out twice';
    case 'numbers-differ':
      return 'the numbers differ';
    case 'too-short':
      return 'much shorter than the source';
    case 'structure-differs':
      return 'the Markdown structure changed';
    case 'cut-off':
      return 'hit the length limit, probably cut off';
    default:
      return issue;
  }
}
