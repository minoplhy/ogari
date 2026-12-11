// SPDX-License-Identifier: MIT
// @ts-check
// DOM building blocks. Data always goes in through textContent or attributes, never
// innerHTML.

/**
 * Create an element. `attrs`: `class`, `text`, `on<event>` handlers, `true` for boolean
 * attributes; null/undefined/false values are skipped.
 * @param {string} tag
 * @param {Record<string, any> | null} [attrs]
 * @param {...any} children  nodes, strings, numbers, arrays; null/false are skipped
 * @returns {HTMLElement}
 */
export function el(tag, attrs, ...children) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v === undefined || v === null || v === false) continue;
    if (k === 'class') e.className = v;
    else if (k === 'text') e.textContent = v;
    else if (k.startsWith('on') && typeof v === 'function') e.addEventListener(k.slice(2), v);
    else if (v === true) e.setAttribute(k, '');
    else e.setAttribute(k, String(v));
  }
  for (const c of children.flat()) {
    if (c === null || c === undefined || c === false || c === '') continue;
    e.append(c instanceof Node ? c : document.createTextNode(String(c)));
  }
  return e;
}

/** @param {string} id */
export function byId(id) {
  const e = document.getElementById(id);
  if (!e) throw new Error('missing #' + id);
  return e;
}

/**
 * Items shown inline; CSS draws the separator between them (see .inline-list).
 * @param {...any} parts  empty parts are dropped
 */
export function inlineList(...parts) {
  return el('span', { class: 'inline-list' },
    parts.filter((p) => p !== null && p !== undefined && p !== false && p !== '')
      .map((p) => (p instanceof Node ? p : el('span', { text: String(p) }))));
}

/** A full-width "nothing here" table row. @param {number} colspan @param {string} text */
export function emptyRow(colspan, text) {
  return el('tr', { class: 'empty-row' }, el('td', { colspan, text }));
}

/**
 * Fill a `.meter` (its first child is the bar). Hidden when there is no limit.
 * @param {HTMLElement} meter
 * @param {number} used
 * @param {number | null} limit
 */
export function setMeter(meter, used, limit) {
  meter.hidden = !limit;
  if (!limit) return;
  const pct = Math.min(100, (used / limit) * 100);
  /** @type {HTMLElement} */ (meter.firstElementChild).style.width = pct + '%';
  meter.classList.toggle('high', pct >= 80 && pct < 100);
  meter.classList.toggle('full', pct >= 100);
  meter.setAttribute('role', 'meter');
  meter.setAttribute('aria-valuemin', '0');
  meter.setAttribute('aria-valuemax', '100');
  meter.setAttribute('aria-valuenow', String(Math.round(pct)));
}

/** Save text as a file (ShareX configs). @param {string} filename @param {string} text */
export function downloadText(filename, text) {
  const url = URL.createObjectURL(new Blob([text], { type: 'application/octet-stream' }));
  const a = el('a', { href: url, download: filename });
  document.body.append(a); a.click(); a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

let seq = 0;
/** A page-unique id for label/aria wiring. @param {string} [prefix] */
export function uid(prefix) {
  return (prefix || 'o') + '-' + (++seq);
}
