// SPDX-License-Identifier: MIT
'use strict';
(async () => {
  const { api, el, toast, copy, listView } = OGARI;
  const me = await OGARI.init();
  const rows = document.getElementById('rows');
  const search = document.getElementById('search');
  const all = document.getElementById('all');

  function row(l) {
    return el('tr', {},
      el('td', {}, el('a', { href: l.shortUrl, target: '_blank', rel: 'noopener noreferrer', text: l.slug }), ' ',
        el('button', { class: 'ghost small', type: 'button', onclick: () => copy(l.shortUrl), text: 'Copy' })),
      el('td', { class: 'url', title: l.url, text: l.url }),
      el('td', { text: String(l.hits) }),
      el('td', { class: 'muted', text: l.username }),
      el('td', {},
        el('button', { class: 'ghost small', type: 'button', onclick: () => edit(l), text: 'Edit' }), ' ',
        el('button', { class: 'ghost small', type: 'button', onclick: () => remove(l), text: 'Delete' })));
  }

  let seq = 0;
  async function load() {
    const mine = ++seq;
    try {
      const r = await api('GET', 'api/links?' + view.query());
      if (mine !== seq || !view.settle(r)) return; // a newer request superseded this one
      rows.replaceChildren(...r.items.map(row));
      view.pager(document.getElementById('pager'), r);
    } catch (e) { toast(e.message, 'error'); }
  }

  async function edit(l) {
    const url = window.prompt('New destination for ' + l.slug, l.url);
    if (!url || url === l.url) return;
    try { await api('PATCH', 'api/links/' + encodeURIComponent(l.slug), { url }); load(); }
    catch (e) { toast(e.message, 'error'); }
  }

  async function remove(l) {
    if (!window.confirm('Delete short link ' + l.slug + '?')) return;
    try { await api('DELETE', 'api/links/' + encodeURIComponent(l.slug)); load(); }
    catch (e) { toast(e.message, 'error'); }
  }

  document.getElementById('create').addEventListener('submit', async (ev) => {
    ev.preventDefault();
    const res = document.getElementById('result');
    try {
      const body = { url: document.getElementById('url').value };
      const slug = document.getElementById('slug').value.trim();
      if (slug) body.slug = slug;
      const l = await api('POST', 'api/links', body);
      res.replaceChildren('Created ', el('a', { href: l.shortUrl, target: '_blank', rel: 'noopener noreferrer', text: l.shortUrl }), ' ',
        el('button', { class: 'ghost small', type: 'button', onclick: () => copy(l.shortUrl), text: 'Copy' }));
      res.hidden = false;
      ev.target.reset();
      view.first(); load();
    } catch (e) { toast(e.message, 'error'); }
  });
  // Page, page size, search and "All users" live in the URL (?page=&per_page=&q=&all=).
  const view = listView({
    per: 50, key: 'ogari.links.perPage', admin: me.user.is_admin,
    search, all, perSelect: document.getElementById('perPage'),
    top: rows.closest('.card'), load,
  });
  load();
})();
