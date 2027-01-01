import { describe, expect, it } from 'vitest';
import { actionFor } from './shortcuts';

const key = (k: string, mods: Partial<{ ctrl: boolean; meta: boolean; shift: boolean; alt: boolean }> = {}) => ({
  key: k,
  ctrlKey: mods.ctrl ?? false,
  metaKey: mods.meta ?? false,
  shiftKey: mods.shift ?? false,
  altKey: mods.alt ?? false,
});

describe('actionFor', () => {
  it('maps the documented shortcuts', () => {
    expect(actionFor(key('Enter', { ctrl: true }))).toBe('translate');
    expect(actionFor(key('Enter', { meta: true }))).toBe('translate');
    expect(actionFor(key('Escape'))).toBe('cancel');
    expect(actionFor(key('S', { ctrl: true, shift: true }))).toBe('swap');
    expect(actionFor(key('C', { ctrl: true, shift: true }))).toBe('copy');
    expect(actionFor(key('Backspace', { ctrl: true, shift: true }))).toBe('clear');
  });

  it('leaves ordinary typing and editing alone', () => {
    expect(actionFor(key('Enter'))).toBeNull();
    expect(actionFor(key('c', { ctrl: true }))).toBeNull();
    expect(actionFor(key('s', { ctrl: true }))).toBeNull();
    expect(actionFor(key('Enter', { ctrl: true, alt: true }))).toBeNull();
    expect(actionFor(key('x'))).toBeNull();
  });
});
