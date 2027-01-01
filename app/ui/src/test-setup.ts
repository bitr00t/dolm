import '@testing-library/jest-dom/vitest';
// Unmounts what each test rendered.
import '@testing-library/svelte/vitest';

// jsdom has <dialog> but not its methods.
if (!HTMLDialogElement.prototype.showModal) {
  HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) {
    this.open = true;
  };
  HTMLDialogElement.prototype.close = function (this: HTMLDialogElement) {
    this.open = false;
    this.dispatchEvent(new Event('close'));
  };
}
