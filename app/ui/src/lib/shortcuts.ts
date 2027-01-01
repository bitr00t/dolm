// Keyboard shortcuts. Ctrl on Windows and Linux, Cmd on a Mac.

export type Action = 'translate' | 'cancel' | 'swap' | 'copy' | 'clear';

export interface KeyLike {
  key: string;
  ctrlKey: boolean;
  metaKey: boolean;
  shiftKey: boolean;
  altKey: boolean;
}

export const SHORTCUTS: Record<Action, string> = {
  translate: 'Ctrl+Enter',
  cancel: 'Esc',
  swap: 'Ctrl+Shift+S',
  copy: 'Ctrl+Shift+C',
  clear: 'Ctrl+Shift+Backspace',
};

export function actionFor(e: KeyLike): Action | null {
  const mod = (e.ctrlKey || e.metaKey) && !e.altKey;
  const key = e.key.length === 1 ? e.key.toLowerCase() : e.key;
  if (key === 'Escape' && !mod && !e.shiftKey) return 'cancel';
  if (!mod) return null;
  if (key === 'Enter' && !e.shiftKey) return 'translate';
  if (!e.shiftKey) return null;
  if (key === 's') return 'swap';
  if (key === 'c') return 'copy';
  if (key === 'Backspace') return 'clear';
  return null;
}
