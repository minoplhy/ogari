// SPDX-License-Identifier: MIT
// @ts-check
// Small reusable pieces: message boxes and "copy this secret" rows.

import { el } from '../core/dom.js';
import { icon } from '../core/icons.js';
import { copy } from './clipboard.js';

const MSG_ICON = { ok: 'ok', error: 'alert', warn: 'alert', '': 'info' };

/**
 * Fill and show a `.msg` box (keeps its role attribute from the template).
 * @param {HTMLElement} box
 * @param {'ok' | 'error' | 'warn' | ''} kind
 * @param {...any} content  text or nodes
 */
export function showMsg(box, kind, ...content) {
  box.className = 'msg' + (kind ? ' ' + kind : '');
  box.replaceChildren(icon(MSG_ICON[kind]), el('div', { class: 'body' }, ...content));
  box.hidden = false;
}

/**
 * A one-time secret (API key, temporary password) with a copy button.
 * @param {string} label  e.g. "Copy this key now — it will not be shown again:"
 * @param {string} value
 * @param {string} what   used in the button label and toast, e.g. "key"
 */
export function secretBox(label, value, what) {
  return [
    el('div', { text: label }),
    el('div', { class: 'secret' }, el('code', { text: value }),
      el('button', { class: 'mini', type: 'button', 'aria-label': 'Copy ' + what,
        onclick: () => copy(value, what.charAt(0).toUpperCase() + what.slice(1) + ' copied') }, icon('copy'))),
  ];
}
