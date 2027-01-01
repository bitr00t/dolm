import { $, browser, expect } from '@wdio/globals';

export const source = () => $('textarea[aria-label="Source text"]');
export const translation = () => $('textarea[aria-label="Translation"]');
export const button = (name: string) => $(`button=${name}`);

/// Put text into the source pane the way a paste does: all at once, with
/// one input event. Typing a long text key by key would take minutes.
export async function paste(text: string) {
  await browser.execute((value: string) => {
    const area = document.querySelector<HTMLTextAreaElement>('textarea[aria-label="Source text"]')!;
    area.focus();
    area.value = value;
    area.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertFromPaste' }));
  }, text);
}

/// Wait until a model is loaded and the status bar says which.
export async function waitForModel(timeout = 60_000) {
  await expect($('[data-testid="status"]')).toHaveText(/·/, { wait: timeout });
}
