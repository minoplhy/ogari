// SPDX-License-Identifier: MIT
// @ts-check
// In-page confirm and prompt dialogs, instead of the blocking, unstyled native
// window.confirm/prompt. Esc and a backdrop click cancel; focus returns to whatever
// had it before.

import { el, uid } from '../core/dom.js';

/**
 * @param {HTMLDialogElement} d
 * @param {HTMLElement} focusEl
 * @param {(returnValue: string) => void} onClose
 */
function show(d, focusEl, onClose) {
  const back = /** @type {HTMLElement | null} */ (document.activeElement);
  document.body.append(d);
  d.addEventListener('click', (e) => { if (e.target === d) d.close('cancel'); });
  d.addEventListener('close', () => {
    onClose(d.returnValue);
    d.remove();
    if (back && back.isConnected && typeof back.focus === 'function') back.focus();
  }, { once: true });
  d.showModal();
  focusEl.focus();
}

/**
 * @param {{ title: string, body?: string, confirmText?: string, cancelText?: string, danger?: boolean }} o
 * @returns {Promise<boolean>}
 */
export function confirmDialog(o) {
  return new Promise((resolve) => {
    const id = uid('dlg');
    const cancel = el('button', { class: 'btn ghost', type: 'submit', value: 'cancel', text: o.cancelText || 'Cancel' });
    const ok = el('button', { class: 'btn' + (o.danger === false ? '' : ' danger'), type: 'submit', value: 'ok', text: o.confirmText || 'Delete' });
    const d = /** @type {HTMLDialogElement} */ (el('dialog', { class: 'dlg', 'aria-labelledby': id + 't', 'aria-describedby': o.body ? id + 'b' : null },
      el('form', { method: 'dialog', class: 'body' },
        el('h2', { id: id + 't', text: o.title }),
        o.body ? el('p', { id: id + 'b', text: o.body }) : null,
        el('div', { class: 'row end' }, cancel, ok))));
    show(d, cancel, (v) => resolve(v === 'ok')); // focus starts on the safe choice
  });
}

/**
 * @param {{ title: string, label: string, value?: string, type?: string, hint?: string,
 *           confirmText?: string, readonly?: boolean, required?: boolean }} o
 * @returns {Promise<string | null>}  null when cancelled
 */
export function promptDialog(o) {
  return new Promise((resolve) => {
    const id = uid('dlg');
    /** @type {string | null} */
    let value = null;
    const input = /** @type {HTMLInputElement} */ (el('input', {
      id: id + 'i', type: o.type || 'text', value: o.value || '', readonly: !!o.readonly,
      required: o.required !== false && !o.readonly, 'aria-describedby': o.hint ? id + 'h' : null,
      autocomplete: 'off', spellcheck: 'false',
    }));
    const cancel = el('button', { class: 'btn ghost', type: 'button', text: o.readonly ? 'Close' : 'Cancel' });
    const ok = o.readonly ? null : el('button', { class: 'btn', type: 'submit', text: o.confirmText || 'Save' });
    const form = el('form', { class: 'body' },
      el('h2', { id: id + 't', text: o.title }),
      el('div', {}, el('label', { for: id + 'i', text: o.label }), input,
        o.hint ? el('span', { class: 'hint', id: id + 'h', text: o.hint }) : null),
      el('div', { class: 'row end' }, cancel, ok));
    const d = /** @type {HTMLDialogElement} */ (el('dialog', { class: 'dlg', 'aria-labelledby': id + 't' }, form));
    cancel.addEventListener('click', () => d.close('cancel'));
    form.addEventListener('submit', (e) => {
      e.preventDefault();
      if (!input.reportValidity()) return;
      value = input.value;
      d.close('ok');
    });
    show(d, input, (v) => resolve(v === 'ok' ? value : null));
    input.select();
  });
}
