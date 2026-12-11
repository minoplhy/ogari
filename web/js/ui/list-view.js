// SPDX-License-Identifier: MIT
// @ts-check
// List state kept in the URL (?page=&per_page=&q=&all=), so a refresh, Back/Forward and
// shared links land on the exact page. Shared by the Files and Links pages.

import { el } from '../core/dom.js';
import { getPref, setPref } from '../core/prefs.js';
import { renderPager } from './pager.js';

const PAGE_SIZES = [24, 48, 96, 192];

/** @param {string | null} v */
const posInt = (v) => { const n = parseInt(v || '', 10); return Number.isFinite(n) && n > 0 ? n : null; };

/** Debounce: run `fn` once input settles. @param {(...a: any[]) => void} fn @param {number} ms */
export function debounce(fn, ms) {
  /** @type {ReturnType<typeof setTimeout> | undefined} */
  let t;
  return (/** @type {any[]} */ ...a) => { clearTimeout(t); t = setTimeout(() => fn(...a), ms); };
}

/**
 * @param {{ per: number, key: string, admin: boolean, search: HTMLInputElement,
 *           all: HTMLInputElement, perSelect: HTMLSelectElement, top?: HTMLElement | null,
 *           load: () => void }} o
 */
export function listView(o) {
  const s = { page: 1, per: o.per, q: '', all: false };

  function sizes() {
    const list = PAGE_SIZES.includes(s.per) ? PAGE_SIZES : [...PAGE_SIZES, s.per].sort((a, b) => a - b);
    o.perSelect.replaceChildren(...list.map((n) => el('option', { value: n, text: n + ' per page' })));
    o.perSelect.value = String(s.per);
  }
  function fromUrl() {
    const p = new URLSearchParams(location.search);
    s.page = posInt(p.get('page')) || 1;
    s.per = posInt(p.get('per_page')) || posInt(getPref(o.key, '')) || o.per;
    s.q = (p.get('q') || '').trim();
    s.all = o.admin && p.get('all') === '1';
    o.search.value = s.q;
    o.all.checked = s.all;
    sizes();
  }
  // Page URL without default values, so a plain page URL stays clean.
  /** @param {number} page */
  function href(page) {
    const q = new URLSearchParams();
    if (s.q) q.set('q', s.q);
    if (s.all) q.set('all', '1');
    if (s.per !== o.per) q.set('per_page', String(s.per));
    if (page > 1) q.set('page', String(page));
    const qs = q.toString();
    return location.pathname + (qs ? '?' + qs : '');
  }
  /** @param {boolean} push */
  function write(push) {
    const url = href(s.page);
    if (url === location.pathname + location.search) return;
    history[push ? 'pushState' : 'replaceState'](null, '', url);
  }
  /** @param {number} page */
  function go(page) {
    s.page = page;
    write(true);
    o.load();
    if (o.top && o.top.getBoundingClientRect().top < 0) o.top.scrollIntoView({ block: 'start' });
  }
  // Back to page 1 (new upload, new link, search change), without a history entry.
  function first() { s.page = 1; write(false); }

  o.search.addEventListener('input', debounce(() => {
    if (o.search.value.trim() === s.q) return;
    s.q = o.search.value.trim(); first(); o.load();
  }, 300));
  o.all.addEventListener('change', () => { s.all = o.all.checked; first(); o.load(); });
  o.perSelect.addEventListener('change', () => {
    const n = posInt(o.perSelect.value) || o.per;
    const firstItem = (s.page - 1) * s.per; // keep the first visible item in view
    s.per = n;
    s.page = Math.floor(firstItem / n) + 1;
    setPref(o.key, String(n));
    write(false);
    o.load();
  });
  window.addEventListener('popstate', () => { fromUrl(); o.load(); });
  fromUrl();

  return {
    state: s,
    first,
    /** API query for page p (default: the current page). @param {number} [p] */
    query(p) {
      const q = new URLSearchParams({ page: String(p || s.page), per_page: String(s.per) });
      if (s.q) q.set('q', s.q);
      if (s.all) q.set('all', '1');
      return q;
    },
    /**
     * Check a list response. Returns false when it moved to another page instead (past
     * the end after deletions, or an old link): the caller skips rendering.
     * @param {import('../core/types.js').PageOf<unknown>} r
     */
    settle(r) {
      if (r.per_page !== s.per) { s.per = r.per_page; sizes(); write(false); }
      if (!r.items.length && r.total > 0 && s.page > 1) {
        s.page = Math.ceil(r.total / r.per_page);
        write(false);
        o.load();
        return false;
      }
      s.page = r.page;
      return true;
    },
    /** @param {HTMLElement} container @param {import('../core/types.js').PageOf<unknown>} r */
    pager(container, r) {
      renderPager(container, { page: r.page, perPage: r.per_page, total: r.total, go, hrefFor: href });
    },
  };
}
