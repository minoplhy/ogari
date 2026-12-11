// SPDX-License-Identifier: MIT
// @ts-check
// Busy buttons and the standard submit flow: prevent the page load, disable the submit
// button while working, report failures.

import { toastError } from './toast.js';

/**
 * Disable a button while `fn` runs.
 * @template T
 * @param {HTMLElement} btn
 * @param {() => Promise<T>} fn
 * @returns {Promise<T>}
 */
export async function busy(btn, fn) {
  const b = /** @type {HTMLButtonElement} */ (btn);
  b.disabled = true;
  b.setAttribute('aria-busy', 'true');
  try { return await fn(); } finally { b.disabled = false; b.removeAttribute('aria-busy'); }
}

/**
 * @param {HTMLFormElement} form
 * @param {(form: HTMLFormElement) => Promise<void>} fn
 * @param {{ onError?: (e: unknown) => void }} [opts]  default: an error toast
 */
export function onSubmit(form, fn, opts = {}) {
  form.addEventListener('submit', async (ev) => {
    ev.preventDefault();
    const btn = form.querySelector('button[type=submit]');
    const run = async () => {
      try { await fn(form); } catch (e) { (opts.onError || toastError)(e); }
    };
    if (btn) await busy(/** @type {HTMLElement} */ (btn), run); else await run();
  });
}
