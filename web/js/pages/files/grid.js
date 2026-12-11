// SPDX-License-Identifier: MIT
// @ts-check
// Grid tiles (also used by the list view, which CSS lays out differently), loading
// placeholders and the empty state.

import { el, inlineList } from '../../core/dom.js';
import { icon } from '../../core/icons.js';
import { fmtBytes, fmtRel } from '../../core/format.js';
import { kindOf, kindVisual } from './kinds.js';

/** @typedef {import('../../core/types.js').FileItem} FileItem */

/** Status pills. @param {FileItem} f @param {boolean} withOwner */
export function badges(f, withOwner) {
  return [
    f.status === 'missing' ? el('span', { class: 'badge bad' }, icon('alert'), 'Missing in bucket') : null,
    f.quarantined ? el('span', { class: 'badge warn' }, icon('shield'), 'Quarantined') : null,
    withOwner ? el('span', { class: 'badge', text: f.username }) : null,
  ].filter(Boolean);
}

/** @param {FileItem} f @param {HTMLElement} li */
function visual(f, li) {
  if (!f.thumbnailUrl) {
    li.classList.add('nonimg');
    return kindVisual(f);
  }
  // loading/decoding/fetchpriority before src, so the browser honours them.
  const img = el('img', { alt: '', loading: 'lazy', decoding: 'async', fetchpriority: 'low', src: f.thumbnailUrl });
  img.addEventListener('load', () => img.classList.add('ready'), { once: true });
  img.addEventListener('error', () => { img.replaceWith(kindVisual(f)); li.classList.add('nonimg'); }, { once: true });
  return img;
}

/**
 * @param {FileItem} f
 * @param {number} index  position on the page (read back by the click handlers)
 * @param {{ selected: boolean, showOwner: boolean, onSelect: (on: boolean) => void }} o
 */
export function tile(f, index, o) {
  const li = el('li', { class: 'tile' + (o.selected ? ' selected' : '') });
  li.dataset.i = String(index);
  const cb = /** @type {HTMLInputElement} */ (el('input', { type: 'checkbox', 'aria-label': 'Select ' + f.original }));
  cb.checked = o.selected;
  cb.addEventListener('change', () => o.onSelect(cb.checked));
  li.append(
    el('button', { class: 'tile-open', type: 'button', 'aria-label': f.original + ', ' + fmtBytes(f.size) + ', open details' },
      el('span', { class: 'thumbbox' }, visual(f, li)),
      el('span', { class: 'meta' },
        el('span', { class: 'n', text: f.original }),
        el('span', { class: 's' }, inlineList(fmtBytes(f.size), fmtRel(f.created_at)))),
      kindOf(f) === 'video' && f.thumbnailUrl ? el('span', { class: 'play' }, icon('play')) : null,
      el('span', { class: 'strip', 'aria-hidden': 'true', text: f.original })),
    el('span', { class: 'pills' }, badges(f, o.showOwner)),
    el('label', { class: 'pick' }, cb, el('span', { class: 'ring' }, icon('check'))));
  return li;
}

/** Thumbnails already in the cache never fire `load` late; mark them ready. @param {HTMLElement} grid */
export function markCachedReady(grid) {
  grid.querySelectorAll('img').forEach((img) => { if (img.complete && img.naturalWidth) img.classList.add('ready'); });
}

/** @param {number} n */
export function skeletonTiles(n) {
  return Array.from({ length: n }, () => el('li', { class: 'tile skel', 'aria-hidden': 'true' }));
}

/** @param {boolean} searching */
export function emptyState(searching) {
  return el('li', { class: 'empty' }, icon(searching ? 'search' : 'upload'),
    el('div', { text: searching ? 'No files match your search.' : 'No files yet. Upload something to get started.' }));
}
