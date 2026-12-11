// SPDX-License-Identifier: MIT
// @ts-check
// Files page: wires the toolbar, grid, selection, detail card and uploads together, and
// loads pages of files (state in the URL, next page prefetched).

import { bootApp } from '../../boot.js';
import { api } from '../../core/api.js';
import { byId, el, setMeter } from '../../core/dom.js';
import { icon } from '../../core/icons.js';
import { fmtQuota, plural } from '../../core/format.js';
import { getPref, setPref } from '../../core/prefs.js';
import { confirmDialog } from '../../ui/dialog.js';
import { listView } from '../../ui/list-view.js';
import { toast, toastError } from '../../ui/toast.js';
import { emptyState, markCachedReady, skeletonTiles, tile } from './grid.js';
import { bindTileGestures, createSelection } from './selection.js';
import { initUploads } from './upload.js';
import { createViewer } from './viewer.js';

/** @typedef {import('../../core/types.js').FileItem} FileItem */

const me = await bootApp();
const isAdmin = me.user.is_admin;
const grid = byId('grid');
const allUsers = /** @type {HTMLInputElement} */ (byId('all'));
/** files on the current page, in grid order @type {FileItem[]} */
let items = [];

// --- Quota -------------------------------------------------------------------------
/** @param {import('../../core/types.js').Quota} q */
function showQuota(q) {
  byId('quota').textContent = fmtQuota(q);
  const meter = byId('quotaMeter');
  meter.setAttribute('aria-label', 'Storage used');
  setMeter(meter, q.used, q.limit);
}
showQuota(me.quota);
byId('privacy').hidden = !me.stripMetadata;
async function refreshQuota() {
  try { showQuota((await api('GET', 'api/me')).quota); } catch (_) { /* keep the old figure */ }
}

// --- View preferences (per browser) ------------------------------------------------
/** @param {string} attr @param {string} value */
function press(attr, value) {
  document.querySelectorAll('[' + attr + ']').forEach((b) => b.setAttribute('aria-pressed', String(b.getAttribute(attr) === value)));
}
/** @param {string} v */
function setView(v) { grid.classList.toggle('list', v === 'list'); press('data-view', v); }
/** @param {string} d */
function setDensity(d) { grid.classList.remove('d-s', 'd-m', 'd-l'); grid.classList.add('d-' + d); press('data-density', d); }
setView(getPref('ogari.files.view', 'grid'));
setDensity(getPref('ogari.files.density', 'm'));
document.querySelectorAll('[data-view]').forEach((b) => b.addEventListener('click', () => {
  const v = b.getAttribute('data-view') || 'grid'; setView(v); setPref('ogari.files.view', v);
}));
document.querySelectorAll('[data-density]').forEach((b) => b.addEventListener('click', () => {
  const d = b.getAttribute('data-density') || 'm'; setDensity(d); setPref('ogari.files.density', d);
}));

// --- Selection ---------------------------------------------------------------------
const selection = createSelection({
  grid, bar: byId('selbar'), count: byId('selCount'), selectPage: byId('selectPage'),
  names: () => items.map((f) => f.name),
});
// The selection bar lives in the shared bottom dock, above the phone tab bar.
const dock = document.querySelector('.dock');
if (dock) dock.prepend(byId('selbar'));
byId('selClear').addEventListener('click', () => selection.clear());
byId('deleteSelected').addEventListener('click', () => remove(selection.names()));

/** Ask, delete, report. @param {string[]} names @returns {Promise<boolean>} */
async function remove(names) {
  if (!names.length) return false;
  const one = names.length === 1;
  const f = one ? items.find((x) => x.name === names[0]) : null;
  const ok = await confirmDialog({
    title: one ? 'Delete “' + (f ? f.original : names[0]) + '”?' : 'Delete ' + names.length + ' files?',
    body: one ? 'The file is removed from storage permanently and its link stops working.'
      : 'They are removed from storage permanently and their links stop working.',
    confirmText: 'Delete',
  });
  if (!ok) return false;
  try {
    const r = await api('POST', 'api/files/delete', { names });
    selection.forget(names);
    const failed = r.failed.length ? ', ' + r.failed.length + ' failed' : '';
    toast('Deleted ' + plural(r.deleted.length, 'file') + failed, r.failed.length ? 'error' : undefined);
    refresh(); refreshQuota();
    return true;
  } catch (e) { toastError(e); return false; }
}

// --- Detail card -------------------------------------------------------------------
/** @param {string} name */
function tileButton(name) {
  const li = grid.children[items.findIndex((f) => f.name === name)];
  return li ? /** @type {HTMLElement | null} */ (li.querySelector('.tile-open')) : null;
}
const viewer = createViewer({ items: () => items, tileButton, isAdmin, remove, refresh: () => refresh() });

bindTileGestures(grid, {
  onTap(i, button) {
    const f = items[i];
    if (!f) return;
    if (selection.size) selection.toggle(f.name); else viewer.open(i, button);
  },
  onLongPress(i) { if (items[i]) selection.toggle(items[i].name); },
});

// --- Loading -----------------------------------------------------------------------
// Paging must never wait behind thumbnails: a navigation cancels the old page's image
// downloads and list request first, asks for the new list with high priority, and the
// next page's list is prefetched (its thumbnails still load lazily).
/** @type {AbortController | null} */
let listCtl = null;
/** @type {AbortController | null} */
let prefetchCtl = null;
/** @type {Map<string, import('../../core/types.js').PageOf<FileItem>>} */
const prefetched = new Map();
let firstRender = true;

/** @param {number} [p] */
const listUrl = (p) => 'api/files?' + view.query(p);

/** @param {import('../../core/types.js').PageOf<FileItem>} r */
function render(r) {
  items = r.items;
  if (items.length) {
    grid.replaceChildren(...items.map((f, i) => tile(f, i, {
      selected: selection.has(f.name),
      showOwner: allUsers.checked,
      onSelect: (on) => selection.set(f.name, on),
    })));
    markCachedReady(grid);
  } else {
    grid.replaceChildren(emptyState(!!view.state.q));
  }
  byId('count').textContent = plural(r.total, 'file');
  view.pager(byId('pager'), r);
  selection.update();
  viewer.sync();
  if (firstRender) { firstRender = false; viewer.openFromHash(); }
}

async function load() {
  const url = listUrl();
  if (listCtl) listCtl.abort();
  if (prefetchCtl) { prefetchCtl.abort(); prefetchCtl = null; }
  grid.querySelectorAll('img').forEach((img) => img.removeAttribute('src')); // cancel thumbnail downloads
  const ctl = new AbortController();
  listCtl = ctl;
  let r = prefetched.get(url);
  prefetched.clear();
  if (!r) {
    if (!grid.querySelector('.tile:not(.skel)')) grid.replaceChildren(...skeletonTiles(Math.min(view.state.per, 24)));
    grid.setAttribute('aria-busy', 'true');
    try {
      r = await api('GET', url, undefined, { signal: ctl.signal, priority: 'high' });
    } catch (e) {
      if (e instanceof Error && e.name === 'AbortError') return;
      grid.removeAttribute('aria-busy');
      if (grid.querySelector('.skel')) grid.replaceChildren();
      toastError(e);
      return;
    }
  }
  if (ctl !== listCtl || !r) return;
  grid.removeAttribute('aria-busy');
  if (!view.settle(r)) return;
  render(r);
  if (r.page * r.per_page < r.total) {
    const next = listUrl(r.page + 1);
    prefetchCtl = new AbortController();
    api('GET', next, undefined, { signal: prefetchCtl.signal, priority: 'low' })
      .then((x) => prefetched.set(next, x))
      .catch(() => { /* aborted or offline: fetched normally on click */ });
  }
}

// After any change the prefetched page may be stale.
function refresh() { prefetched.clear(); load(); }

// --- Uploads -----------------------------------------------------------------------
const uploads = initUploads({
  me, progressList: byId('progress'),
  onFinished() { view.first(); refresh(); refreshQuota(); },
});
byId('pick').addEventListener('click', uploads.pick);
// Phones: a compact upload button in the top bar (the shared header has no page slots).
const top = document.querySelector('.top');
if (top) {
  top.append(el('button', { class: 'btn icon top-upload', type: 'button', 'aria-label': 'Upload files', onclick: uploads.pick }, icon('upload')));
}

// Page, page size, search and "All users" live in the URL (?page=&per_page=&q=&all=).
const view = listView({
  per: 48, key: 'ogari.files.perPage', admin: isAdmin,
  search: /** @type {HTMLInputElement} */ (byId('search')), all: allUsers,
  perSelect: /** @type {HTMLSelectElement} */ (byId('perPage')),
  top: byId('main'), load,
});
load();
