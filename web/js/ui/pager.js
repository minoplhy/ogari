// SPDX-License-Identifier: MIT
// @ts-check
// Numbered pager: < 1 … 4 5 [6] 7 8 … 20 >. Pages are real links, so middle-click and
// "open in new tab" work; a plain click calls go(n) without a reload. On phones the CSS
// shows only < Page 6 of 20 >.

import { el } from '../core/dom.js';
import { icon } from '../core/icons.js';

/**
 * @param {HTMLElement} container  usually a <nav>
 * @param {{ page: number, perPage: number, total: number,
 *           go: (n: number) => void, hrefFor: (n: number) => string }} o
 */
export function renderPager(container, { page, perPage, total, go, hrefFor }) {
  container.replaceChildren();
  const pages = Math.max(1, Math.ceil(total / perPage));
  if (pages <= 1) return;
  if (container.tagName !== 'NAV') container.setAttribute('role', 'navigation');
  container.setAttribute('aria-label', 'Pages');

  /** @param {number} n @param {string | Node} content @param {string} [label] @param {string} [extra] */
  const link = (n, content, label, extra) => {
    const cls = 'pg' + (extra ? ' ' + extra : '');
    if (n < 1 || n > pages) return el('span', { class: cls + ' disabled', 'aria-hidden': 'true' }, content);
    if (n === page && !label) return el('span', { class: cls + ' current', 'aria-current': 'page' }, content);
    const a = el('a', { class: cls, href: hrefFor(n), 'aria-label': label }, content);
    a.addEventListener('click', (e) => {
      if (e.button !== 0 || e.ctrlKey || e.metaKey || e.shiftKey || e.altKey) return;
      e.preventDefault();
      go(n);
    });
    return a;
  };

  const nums = new Set([1, pages]);
  for (let i = page - 2; i <= page + 2; i++) if (i >= 1 && i <= pages) nums.add(i);
  const sorted = Array.from(nums).sort((a, b) => a - b);
  const items = [link(page - 1, icon('chevL'), 'Previous page', 'nav')];
  sorted.forEach((n, i) => {
    const gap = i ? n - sorted[i - 1] : 1;
    if (gap === 2) items.push(link(n - 1, String(n - 1)));
    else if (gap > 2) items.push(el('span', { class: 'pg gap', 'aria-hidden': 'true' }, icon('more')));
    items.push(link(n, String(n)));
  });
  items.push(el('span', { class: 'pg-compact', text: 'Page ' + page + ' of ' + pages }));
  items.push(link(page + 1, icon('chevR'), 'Next page', 'nav'));
  if (pages > 7) items.push(jumpBox(page, pages, go));
  container.append(...items);
}

/** @param {number} page @param {number} pages @param {(n: number) => void} go */
function jumpBox(page, pages, go) {
  const jump = /** @type {HTMLInputElement} */ (el('input', {
    type: 'number', min: 1, max: pages, class: 'jump', placeholder: 'Page', 'aria-label': 'Go to page', inputmode: 'numeric',
  }));
  jump.addEventListener('keydown', (e) => {
    if (e.key !== 'Enter') return;
    const n = Math.min(pages, Math.max(1, parseInt(jump.value, 10) || page));
    if (n !== page) go(n);
  });
  return jump;
}
