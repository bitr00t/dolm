// Copy a translation to the clipboard.
//
// The app copies it itself where it can keep it out of the clipboard
// history and the cloud clipboard, which is Windows for now. Elsewhere the
// webview copies it, with the async clipboard API or, where a webview lacks
// that, the old way.

import type { Api } from './api';

/// True when the app copied it privately, false when the webview did.
export async function copyText(api: Api, text: string): Promise<boolean> {
  if (await api.copyText(text)) return true;
  await webviewCopy(text);
  return false;
}

async function webviewCopy(text: string): Promise<void> {
  if (navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(text);
      return;
    } catch {
      // Fall through to the old way.
    }
  }
  const area = document.createElement('textarea');
  area.value = text;
  area.setAttribute('readonly', '');
  area.className = 'offscreen';
  document.body.appendChild(area);
  area.select();
  const ok = document.execCommand('copy');
  area.remove();
  if (!ok) throw new Error('the clipboard is not available');
}
