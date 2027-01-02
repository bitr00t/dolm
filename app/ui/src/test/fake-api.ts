// A stand-in for the Rust side: records what the UI asks and lets a test
// decide when and what the "backend" answers.

import { vi } from 'vitest';
import type {
  Api,
  FlagRecord,
  JobEvent,
  Lang,
  ModelRow,
  Settings,
  Startup,
  Status,
  UnitRecord,
} from '../lib/api';

export const SETTINGS: Settings = {
  model: 'hy-mt2-7b-q4_k_m',
  'models-dir': null,
  'gpu-layers': null,
  'context-tokens': 4096,
  from: 'en',
  to: 'de',
  detect: true,
  theme: 'system',
  'clipboard-clear-seconds': 30,
  'screen-capture': false,
  glossary: null,
  'pin-missed-terms': false,
};

export const MODELS: ModelRow[] = [
  { id: 'hy-mt2-7b-q4_k_m', family: 'hy-mt2', quant: 'Q4_K_M', params: '7B', state: 'ready' },
  { id: 'hy-mt2-7b-q6_k', family: 'hy-mt2', quant: 'Q6_K', params: '7B', state: 'ready' },
  { id: 'translategemma-4b-q8_0', family: 'translategemma', quant: 'Q8_0', params: '4B', state: 'not-imported' },
];

export const LOADED: Status = {
  model: {
    id: 'hy-mt2-7b-q4_k_m',
    name: 'hy-mt2 7B',
    quant: 'Q4_K_M',
    gpu: 'Quadro RTX 4000',
    gpuLayers: 32,
    layers: 32,
    vramBytes: 4.6 * 2 ** 30,
    loadMs: 2100,
  },
  loading: null,
  loadError: null,
  job: null,
  lastJob: null,
};

export class FakeApi implements Api {
  sinks: Array<(e: JobEvent) => void> = [];
  nextJob = 1;
  detected: Lang | null = null;
  settings_: Settings = SETTINGS;
  status_: Status = LOADED;
  modelHandler: ((s: Status) => void) | null = null;
  dropHandler: ((paths: string[]) => void) | null = null;

  startup = vi.fn(
    async (): Promise<Startup> => ({
      settings: this.settings_,
      settingsError: null,
      modelsDir: '/models',
      models: MODELS,
      status: this.status_,
      loading: null,
    }),
  );
  status = vi.fn(async () => this.status_);
  models = vi.fn(async () => MODELS);
  loadModel = vi.fn(async (id: string) => {
    this.status_ = { ...LOADED, model: { ...LOADED.model!, id } };
    return this.status_.model!;
  });
  translate = vi.fn(async (_args: unknown, onEvent: (e: JobEvent) => void) => {
    this.sinks.push(onEvent);
    return this.nextJob++;
  });
  retryUnit = vi.fn(async (_args: unknown, onEvent: (e: JobEvent) => void) => {
    this.sinks.push(onEvent);
    return this.nextJob++;
  });
  checkGlossary = vi.fn(async (_path: string) => ({ entries: 12, skipped: 1 }));
  cancel = vi.fn(async () => true);
  detectLanguage = vi.fn(async () => this.detected);
  saveSettings = vi.fn(async (settings: Settings) => ({
    settings,
    settingsError: null,
    modelsDir: settings['models-dir'] ?? '/models',
    models: MODELS,
    status: this.status_,
    loading: null,
  }));
  importModel = vi.fn(async (_id: string, onProgress: (f: number) => void) => {
    onProgress(0.5);
    onProgress(1);
    return MODELS;
  });
  private_ = true;
  copyText = vi.fn(async () => this.private_);
  openFile = vi.fn(async (path: string) => ({ text: `text of ${path}`, markdown: path.endsWith('.md') }));
  onModelChanged = vi.fn(async (h: (s: Status) => void) => {
    this.modelHandler = h;
    return () => {};
  });
  onFileDropped = vi.fn(async (h: (paths: string[]) => void) => {
    this.dropHandler = h;
    return () => {};
  });

  /// Send an event to the latest job.
  emit(event: JobEvent) {
    this.sinks[this.sinks.length - 1](event);
  }

  done(cancelled = false, flags: FlagRecord[] = [], units: UnitRecord[] = []) {
    this.emit({
      kind: 'done',
      cancelled,
      stats: {
        units: 1,
        chunks: 1,
        retries: 0,
        pinned: 0,
        promptTokens: 20,
        generatedTokens: 10,
        tokensPerSecond: 48.2,
        totalMs: 900,
      },
      flags,
      units,
    });
  }
}
