// SPDX-License-Identifier: MIT
'use strict';
(async () => {
  const { api, el, toast, fmtBytes, fmtDate, copy, pager, debounce } = OGARI;
  const me = await OGARI.init();
  const grid = document.getElementById('grid');
  const search = document.getElementById('search');
  const all = document.getElementById('all');
  const selectAll = document.getElementById('selectAll');
  const delBtn = document.getElementById('deleteSelected');
  const selected = new Set();
  let page = 1;
  const perPage = 48;

  function showQuota(q) {
    const box = document.getElementById('quota');
    box.textContent = q.limit ? fmtBytes(q.used) + ' of ' + fmtBytes(q.limit) + ' used' : fmtBytes(q.used) + ' used';
  }
  showQuota(me.quota);

  function updateSelection() {
    delBtn.disabled = selected.size === 0;
    delBtn.textContent = selected.size ? 'Delete selected (' + selected.size + ')' : 'Delete selected';
  }

  function tile(f) {
    const ext = (f.name.split('.').pop() || 'file').slice(0, 5);
    const thumb = el('a', { class: 'thumb', href: f.url, target: '_blank', rel: 'noopener' },
      f.thumbnailUrl ? el('img', { src: f.thumbnailUrl, alt: '', loading: 'lazy' }) : el('span', { class: 'ext', text: ext }));
    const cb = el('input', { type: 'checkbox', title: 'Select' });
    cb.checked = selected.has(f.name);
    const t = el('div', { class: 'tile' + (cb.checked ? ' selected' : '') }, thumb,
      el('div', { class: 'meta' },
        el('div', { class: 'name', title: f.original, text: f.original }),
        el('div', { class: 'muted' }, fmtBytes(f.size) + ' · ' + fmtDate(f.created_at)),
        el('div', { class: 'row' },
          f.status === 'missing' ? el('span', { class: 'badge bad', text: 'missing in bucket' }) : null,
          f.quarantined ? el('span', { class: 'badge warn', text: 'quarantined' }) : null,
          all.checked ? el('span', { class: 'badge', text: f.username }) : null),
        el('div', { class: 'actions' }, cb,
          el('button', { class: 'ghost small', type: 'button', onclick: () => copy(f.url), text: 'Copy link' }),
          el('button', { class: 'ghost small right', type: 'button', onclick: () => remove([f.name]), text: 'Delete' }))));
    cb.addEventListener('change', () => {
      if (cb.checked) selected.add(f.name); else selected.delete(f.name);
      t.classList.toggle('selected', cb.checked);
      updateSelection();
    });
    return t;
  }

  async function load() {
    const q = new URLSearchParams({ page, per_page: perPage });
    if (search.value.trim()) q.set('q', search.value.trim());
    if (all.checked) q.set('all', '1');
    try {
      const r = await api('GET', 'api/files?' + q);
      grid.replaceChildren(...r.items.map(tile));
      document.getElementById('count').textContent = r.total + ' file' + (r.total === 1 ? '' : 's');
      pager(document.getElementById('pager'), r.page, r.per_page, r.total, (p) => { page = p; load(); });
      selectAll.checked = false;
    } catch (e) { toast(e.message, 'error'); }
  }

  async function refreshQuota() {
    try { showQuota((await api('GET', 'api/me')).quota); } catch (_) { /* ignore */ }
  }

  async function remove(names) {
    if (!window.confirm('Delete ' + names.length + ' file(s) permanently?')) return;
    try {
      const r = await api('POST', 'api/files/delete', { names });
      names.forEach((n) => selected.delete(n));
      updateSelection();
      toast('Deleted ' + r.deleted.length + (r.failed.length ? ', ' + r.failed.length + ' failed' : ''), r.failed.length ? 'error' : undefined);
      load(); refreshQuota();
    } catch (e) { toast(e.message, 'error'); }
  }

  function upload(file) {
    const bar = el('progress', { max: 100, value: 0 });
    const status = el('span', { class: 'muted', text: 'uploading…' });
    const li = el('li', {}, bar, el('span', { text: file.name }), status);
    document.getElementById('progress').prepend(li);
    return new Promise((resolve) => {
      const fd = new FormData();
      fd.append('file', file, file.name || 'pasted');
      const xhr = new XMLHttpRequest();
      xhr.open('POST', 'api/files');
      xhr.setRequestHeader('X-CSRF-Token', OGARI.csrf);
      xhr.setRequestHeader('Accept', 'application/json');
      xhr.upload.addEventListener('progress', (e) => { if (e.lengthComputable) bar.value = (e.loaded / e.total) * 100; });
      xhr.addEventListener('load', () => {
        let data = null;
        try { data = JSON.parse(xhr.responseText); } catch (_) { /* ignore */ }
        if (xhr.status === 200 && data) {
          bar.value = 100;
          status.replaceChildren(el('a', { href: data.url, target: '_blank', rel: 'noopener', text: data.url }),
            ' ', el('button', { class: 'ghost small', type: 'button', onclick: () => copy(data.url), text: 'Copy' }));
        } else {
          status.textContent = (data && data.error && data.error.message) || ('failed (HTTP ' + xhr.status + ')');
          status.className = 'badge bad';
        }
        resolve();
      });
      xhr.addEventListener('error', () => { status.textContent = 'network error'; status.className = 'badge bad'; resolve(); });
      xhr.send(fd);
    });
  }

  async function uploadAll(files) {
    const list = Array.from(files);
    for (let i = 0; i < list.length; i += 3) await Promise.all(list.slice(i, i + 3).map(upload));
    page = 1; load(); refreshQuota();
  }

  const drop = document.getElementById('drop');
  const picker = document.getElementById('picker');
  drop.addEventListener('click', () => picker.click());
  drop.addEventListener('keydown', (e) => { if (e.key === 'Enter' || e.key === ' ') picker.click(); });
  picker.addEventListener('change', () => { if (picker.files.length) uploadAll(picker.files); picker.value = ''; });
  drop.addEventListener('dragover', (e) => { e.preventDefault(); drop.classList.add('over'); });
  drop.addEventListener('dragleave', () => drop.classList.remove('over'));
  drop.addEventListener('drop', (e) => { e.preventDefault(); drop.classList.remove('over'); if (e.dataTransfer.files.length) uploadAll(e.dataTransfer.files); });
  document.addEventListener('paste', (e) => {
    if (e.target instanceof HTMLInputElement) return;
    const files = Array.from(e.clipboardData.items).filter((i) => i.kind === 'file').map((i) => i.getAsFile()).filter(Boolean);
    if (files.length) uploadAll(files);
  });
  search.addEventListener('input', debounce(() => { page = 1; load(); }, 300));
  all.addEventListener('change', () => { page = 1; load(); });
  selectAll.addEventListener('change', () => {
    grid.querySelectorAll('.tile input[type=checkbox]').forEach((cb) => {
      cb.checked = selectAll.checked;
      cb.dispatchEvent(new Event('change'));
    });
  });
  delBtn.addEventListener('click', () => remove(Array.from(selected)));
  load();
})();
