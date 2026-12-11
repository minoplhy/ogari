// SPDX-License-Identifier: MIT
// @ts-check
// Links page: create, list (state in the URL), edit and delete short links.

import { bootApp } from '../boot.js';
import { api } from '../core/api.js';
import { byId, el, emptyRow } from '../core/dom.js';
import { icon } from '../core/icons.js';
import { plural } from '../core/format.js';
import { copy } from '../ui/clipboard.js';
import { confirmDialog, promptDialog } from '../ui/dialog.js';
import { onSubmit } from '../ui/forms.js';
import { listView } from '../ui/list-view.js';
import { toast, toastError } from '../ui/toast.js';
import { showMsg } from '../ui/widgets.js';

/** @typedef {import('../core/types.js').LinkItem} LinkItem */

const me = await bootApp();
const rows = byId('rows');

/** @param {string} url */
const copyButton = (url) => el('button', { class: 'mini', type: 'button', 'aria-label': 'Copy ' + url, title: 'Copy link',
  onclick: () => copy(url, 'Link copied') }, icon('copy'));

/** @param {LinkItem} l */
function row(l) {
  return el('tr', {},
    el('td', { class: 'wide', 'data-label': 'Short link' },
      el('span', { class: 'slug' }, el('a', { href: l.shortUrl, target: '_blank', rel: 'noopener noreferrer', text: l.slug }), copyButton(l.shortUrl))),
    el('td', { class: 'url wide', 'data-label': 'Destination', title: l.url, text: l.url }),
    el('td', { class: 'num', 'data-label': 'Hits', text: Number(l.hits).toLocaleString() }),
    el('td', { class: 'muted', 'data-label': 'Owner', text: l.username }),
    el('td', { class: 'acts' },
      el('button', { class: 'btn ghost small', type: 'button', 'aria-label': 'Edit ' + l.slug, onclick: () => edit(l) }, icon('edit'), 'Edit'),
      el('button', { class: 'btn danger-ghost small', type: 'button', 'aria-label': 'Delete ' + l.slug, onclick: () => remove(l) }, icon('trash'), 'Delete')));
}

let seq = 0;
async function load() {
  const mine = ++seq;
  try {
    const r = await api('GET', 'api/links?' + view.query());
    if (mine !== seq || !view.settle(r)) return; // a newer request superseded this one
    rows.replaceChildren(...(r.items.length ? r.items.map(row)
      : [emptyRow(5, view.state.q ? 'No links match your search.' : 'No short links yet.')]));
    byId('count').textContent = plural(r.total, 'link');
    view.pager(byId('pager'), r);
  } catch (e) { toastError(e); }
}

/** @param {LinkItem} l */
async function edit(l) {
  const url = await promptDialog({ title: 'Edit ' + l.slug, label: 'Destination URL', value: l.url, type: 'url', confirmText: 'Save' });
  if (!url || url === l.url) return;
  try { await api('PATCH', 'api/links/' + encodeURIComponent(l.slug), { url }); toast('Link updated'); load(); }
  catch (e) { toastError(e); }
}

/** @param {LinkItem} l */
async function remove(l) {
  const ok = await confirmDialog({ title: 'Delete ' + l.slug + '?', body: 'Anyone opening this short link will get a “not found” page.' });
  if (!ok) return;
  try { await api('DELETE', 'api/links/' + encodeURIComponent(l.slug)); toast('Link deleted'); load(); }
  catch (e) { toastError(e); }
}

onSubmit(/** @type {HTMLFormElement} */ (byId('create')), async (form) => {
  const body = { url: /** @type {HTMLInputElement} */ (byId('url')).value };
  const slug = /** @type {HTMLInputElement} */ (byId('slug')).value.trim();
  const l = await api('POST', 'api/links', slug ? { ...body, slug } : body);
  showMsg(byId('result'), 'ok', 'Created ',
    el('a', { href: l.shortUrl, target: '_blank', rel: 'noopener noreferrer', text: l.shortUrl }), ' ',
    el('button', { class: 'btn ghost small', type: 'button', onclick: () => copy(l.shortUrl, 'Link copied') }, icon('copy'), 'Copy'));
  form.reset();
  view.first(); load();
});

// Page, page size, search and "All users" live in the URL (?page=&per_page=&q=&all=).
const view = listView({
  per: 50, key: 'ogari.links.perPage', admin: me.user.is_admin,
  search: /** @type {HTMLInputElement} */ (byId('search')),
  all: /** @type {HTMLInputElement} */ (byId('all')),
  perSelect: /** @type {HTMLSelectElement} */ (byId('perPage')),
  top: byId('tableCard'), load,
});
load();
