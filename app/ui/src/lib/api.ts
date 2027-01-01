// Everything the UI asks of the Rust side goes through here. The App gets an
// `Api` as a prop, so the component tests can hand it a fake one.

import { Channel, invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';

export type Lang = 'de' | 'en';
export type Theme = 'system' | 'light' | 'dark';
export type ModelState = 'ready' | 'not-imported' | 'changed' | 'missing' | 'unpinned' | 'broken';

export interface ModelRow {
  id: string;
  family: string;
  quant: string;
  params: string;
  state: ModelState;
}

export interface ModelStatus {
  id: string;
  name: string;
  quant: string;
  gpu: string | null;
  gpuLayers: number | null;
  layers: number | null;
  vramBytes: number | null;
  loadMs: number;
}

export interface JobStats {
  units: number;
  chunks: number;
  retries: number;
  promptTokens: number;
  generatedTokens: number;
  tokensPerSecond: number | null;
  totalMs: number;
}

export interface FlagRecord {
  start: number;
  end: number;
  line: number;
  issue: string;
  wholeDocument: boolean;
}

export interface Status {
  model: ModelStatus | null;
  loading: string | null;
  loadError: string | null;
  job: number | null;
  lastJob: JobStats | null;
}

// The settings file's keys, as the Rust side names them.
export interface Settings {
  model: string | null;
  'models-dir': string | null;
  'gpu-layers': number | null;
  'context-tokens': number;
  from: Lang;
  to: Lang;
  detect: boolean;
  theme: Theme;
  'clipboard-clear-seconds': number;
  'screen-capture': boolean;
}

export interface Startup {
  settings: Settings;
  settingsError: string | null;
  modelsDir: string;
  models: ModelRow[];
  status: Status;
  loading: string | null;
}

export type JobEvent =
  | { kind: 'text'; text: string }
  | { kind: 'progress'; done: number; total: number }
  | { kind: 'done'; cancelled: boolean; stats: JobStats; flags: FlagRecord[] }
  | { kind: 'failed'; message: string };

export interface OpenedFile {
  text: string;
  markdown: boolean;
}

export interface TranslateArgs {
  text: string;
  from: Lang;
  to: Lang;
  markdown: boolean;
}

export interface Api {
  startup(): Promise<Startup>;
  status(): Promise<Status>;
  models(): Promise<ModelRow[]>;
  loadModel(id: string): Promise<ModelStatus>;
  translate(args: TranslateArgs, onEvent: (event: JobEvent) => void): Promise<number>;
  cancel(job: number): Promise<boolean>;
  detectLanguage(text: string): Promise<Lang | null>;
  saveSettings(settings: Settings): Promise<Startup>;
  importModel(id: string, onProgress: (fraction: number) => void): Promise<ModelRow[]>;
  openFile(path: string): Promise<OpenedFile>;
  /// True when the app copied it privately; false when the UI has to.
  copyText(text: string): Promise<boolean>;
  onModelChanged(handler: (status: Status) => void): Promise<UnlistenFn>;
  onFileDropped(handler: (paths: string[]) => void): Promise<UnlistenFn>;
}

export const tauriApi: Api = {
  startup: () => invoke('startup'),
  status: () => invoke('status'),
  models: () => invoke('models'),
  loadModel: (id) => invoke('load_model', { id }),
  translate: (args, onEvent) => {
    const channel = new Channel<JobEvent>();
    channel.onmessage = onEvent;
    return invoke('translate', { ...args, onEvent: channel });
  },
  cancel: (job) => invoke('cancel', { job }),
  detectLanguage: (text) => invoke('detect_language', { text }),
  saveSettings: (settings) => invoke('save_settings', { settings }),
  importModel: (id, onProgress) => {
    const channel = new Channel<number>();
    channel.onmessage = onProgress;
    return invoke('import_model', { id, onProgress: channel });
  },
  openFile: (path) => invoke('open_file', { path }),
  copyText: (text) => invoke('copy_text', { text }),
  onModelChanged: (handler) => listen<Status>('model-changed', (e) => handler(e.payload)),
  onFileDropped: async (handler) => {
    // Imported here so the tests, which never drop files, don't need the
    // webview module.
    const { getCurrentWebview } = await import('@tauri-apps/api/webview');
    return getCurrentWebview().onDragDropEvent((e) => {
      if (e.payload.type === 'drop') handler(e.payload.paths);
    });
  },
};

export function other(lang: Lang): Lang {
  return lang === 'de' ? 'en' : 'de';
}

export const LANG_NAMES: Record<Lang, string> = { de: 'German', en: 'English' };
