// SPDX-License-Identifier: MIT
// @ts-check
// Toasts. The region is a manual popover so it renders in the top layer, above an open
// modal dialog; errors go to an assertive (role=alert) region.

import { el } from '../core/dom.js';
import { icon } from '../core/icons.js';

/** @type {{ box: HTMLElement, polite: HTMLElement, alert: HTMLElement } | null} */
let regions = null;

function getRegions() {
  if (regions) return regions;
  const polite = el('div', { 'aria-live': 'polite' });
  const alert = el('div', { role: 'alert' });
  const box = el('div', { class: 'toasts', popover: 'manual' }, alert, polite);
  document.body.append(box);
  regions = { box, polite, alert };
  return regions;
}

/** Re-showing moves the popover to the top of the top-layer stack. @param {HTMLElement} box */
function raise(box) {
  if (typeof box.showPopover !== 'function') return;
  try {
    if (box.matches(':popover-open')) box.hidePopover();
    box.showPopover();
  } catch (_) { /* unsupported: stays in normal flow */ }
}

/** @param {HTMLElement} box */
function hideIfEmpty(box) {
  if (box.querySelector('.toast') || typeof box.hidePopover !== 'function') return;
  try { box.hidePopover(); } catch (_) { /* already hidden */ }
}

/** @param {string} message @param {'error'} [kind] */
export function toast(message, kind) {
  const r = getRegions();
  const t = el('div', { class: 'toast' + (kind === 'error' ? ' error' : '') },
    icon(kind === 'error' ? 'alert' : 'ok'), el('span', { text: message }));
  raise(r.box);
  (kind === 'error' ? r.alert : r.polite).append(t);
  setTimeout(() => { t.remove(); hideIfEmpty(r.box); }, kind === 'error' ? 6000 : 3000);
}

/** Toast an error from a failed call. @param {unknown} e */
export function toastError(e) {
  toast(e instanceof Error ? e.message : String(e), 'error');
}
