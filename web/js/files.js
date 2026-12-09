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
      // loading/decoding/fetchpriority before src, so the browser honours them.
      f.thumbnailUrl
        ? el('img', { alt: '', loading: 'lazy', decoding: 'async', fetchpriority: 'low', src: f.thumbnailUrl })
        : el('span', { class: 'ext', text: ext }));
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
          el('button', { class: 'ghost small', type: 'button', onclick: () => openEditor(f), text: 'Edit' }),
          el('button', { class: 'ghost small right', type: 'button', onclick: () => remove([f.name]), text: 'Delete' }))));
    cb.addEventListener('change', () => {
      if (cb.checked) selected.add(f.name); else selected.delete(f.name);
      t.classList.toggle('selected', cb.checked);
      updateSelection();
    });
    return t;
  }

  // Paging must never wait behind thumbnails: a navigation cancels the old page's image
  // downloads and list request first, asks for the new list with high priority, and the
  // next page's list is prefetched (its thumbnails still load lazily).
  let listCtl = null;
  let prefetchCtl = null;
  const prefetched = new Map();

  function listUrl(p) {
    const q = new URLSearchParams({ page: p, per_page: perPage });
    if (search.value.trim()) q.set('q', search.value.trim());
    if (all.checked) q.set('all', '1');
    return 'api/files?' + q;
  }

  function cancelThumbs() {
    grid.querySelectorAll('img').forEach((img) => img.removeAttribute('src'));
  }

  function render(r) {
    grid.replaceChildren(...r.items.map(tile));
    document.getElementById('count').textContent = r.total + ' file' + (r.total === 1 ? '' : 's');
    pager(document.getElementById('pager'), r.page, r.per_page, r.total, (p) => { page = p; load(); });
    selectAll.checked = false;
  }

  async function load() {
    const url = listUrl(page);
    if (listCtl) listCtl.abort();
    if (prefetchCtl) { prefetchCtl.abort(); prefetchCtl = null; }
    cancelThumbs();
    const ctl = new AbortController();
    listCtl = ctl;
    let r = prefetched.get(url);
    prefetched.clear();
    if (!r) {
      grid.classList.add('loading');
      try {
        r = await api('GET', url, undefined, { signal: ctl.signal, priority: 'high' });
      } catch (e) {
        if (e.name === 'AbortError') return;
        grid.classList.remove('loading');
        toast(e.message, 'error');
        return;
      }
    }
    if (ctl !== listCtl) return;
    grid.classList.remove('loading');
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

  // --- Edit dialog: rename, regenerate thumbnail, quarantine (admins) ---------------
  const editor = document.getElementById('editor');
  editor.addEventListener('click', (e) => { if (e.target === editor) editor.close(); });

  async function editAction(fn, okMsg) {
    try {
      const r = await fn();
      toast(okMsg(r));
      editor.close();
      refresh();
    } catch (e) { toast(e.message, 'error'); }
  }

  function openEditor(f) {
    const path = 'api/files/' + encodeURIComponent(f.name);
    const nameInput = el('input', { type: 'text', value: f.original, maxlength: 255, class: 'grow', 'aria-label': 'Display name' });
    const form = el('form', { class: 'row' }, nameInput, el('button', { type: 'submit', text: 'Save name' }));
    form.addEventListener('submit', (e) => {
      e.preventDefault();
      editAction(() => api('PATCH', path, { original: nameInput.value }), () => 'Renamed');
    });
    const actions = el('div', { class: 'row' },
      f.quarantined ? null : el('button', {
        class: 'ghost', type: 'button', text: 'Regenerate thumbnail',
        onclick: () => editAction(() => api('POST', path + '/thumbnail'), () => 'Thumbnail queued'),
      }),
      me.user.is_admin ? el('button', {
        class: f.quarantined ? 'ghost' : 'danger', type: 'button',
        text: f.quarantined ? 'Release from quarantine' : 'Quarantine',
        onclick: () => editAction(
          () => api('POST', path + (f.quarantined ? '/unquarantine' : '/quarantine')),
          (r) => (f.quarantined ? 'Released' : 'Quarantined') + (r.warning ? ' — ' + r.warning : '')),
      }) : null);
    editor.replaceChildren(el('div', { class: 'editor-body' },
      el('h2', { text: 'Edit file' }),
      el('p', { class: 'muted small mono', text: f.name }),
      el('label', { class: 'small muted', text: 'Display name (private: only you see it; the public file keeps its generated name)' }),
      form,
      actions,
      el('div', { class: 'row end' }, el('button', { class: 'ghost', type: 'button', text: 'Close', onclick: () => editor.close() }))));
    editor.showModal();
    nameInput.focus();
    nameInput.select();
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
      refresh(); refreshQuota();
    } catch (e) { toast(e.message, 'error'); }
  }

  // Direct mode: the browser sends bytes straight to the bucket with presigned URLs.
  // If the bucket refuses (no CORS rule yet) or the server says no, fall back to
  // uploading through the server, once per page load.
  let direct = me.uploadMode === 'direct' && me.directReady;
  let fallbackShown = false;
  const FALLBACK = new Error('fallback');
  // This one file goes through the server (which strips it), without disabling direct mode.
  const VIA_SERVER = new Error('via-server');
  document.getElementById('privacy').hidden = !me.stripMetadata;

  // Strip image metadata in the browser before a direct upload (same result as the
  // server). Huge images are left to the server, which streams instead of buffering.
  const STRIP_IN_BROWSER_MAX = 512 * 1024 * 1024;
  async function cleaned(file) {
    if (!me.stripMetadata || !globalThis.OGARI_STRIP) return file;
    const head = new Uint8Array(await file.slice(0, 12).arrayBuffer());
    if (!OGARI_STRIP.detect(head)) return file;
    if (file.size > STRIP_IN_BROWSER_MAX) throw VIA_SERVER;
    let out;
    try {
      out = OGARI_STRIP.strip(new Uint8Array(await file.arrayBuffer()));
    } catch (_) {
      throw VIA_SERVER; // broken image: let the server decide (it rejects or strips)
    }
    return out ? new File([out], file.name, { type: file.type, lastModified: file.lastModified }) : file;
  }
  const active = new Set();

  function useServer() {
    direct = false;
    if (!fallbackShown) {
      fallbackShown = true;
      toast('Direct upload unavailable, uploading through the server');
    }
  }

  function row(file) {
    const bar = el('progress', { max: 100, value: 0 });
    const status = el('span', { class: 'muted', text: 'uploading…' });
    document.getElementById('progress').prepend(el('li', {}, bar, el('span', { text: file.name }), status));
    return {
      progress: (frac) => { bar.value = Math.min(100, frac * 100); },
      done: (data) => {
        bar.value = 100;
        status.className = 'muted';
        status.replaceChildren(el('a', { href: data.url, target: '_blank', rel: 'noopener', text: data.url }),
          ' ', el('button', { class: 'ghost small', type: 'button', onclick: () => copy(data.url), text: 'Copy' }));
      },
      fail: (msg) => { status.textContent = msg; status.className = 'badge bad'; },
    };
  }

  // One XHR, so upload progress is visible. Resolves {status, etag, data}; status 0 means
  // the request never got an answer (network or CORS refusal).
  function send(method, url, headers, body, onProgress) {
    return new Promise((resolve) => {
      const xhr = new XMLHttpRequest();
      xhr.open(method, url);
      Object.entries(headers).forEach(([k, v]) => xhr.setRequestHeader(k, v));
      if (onProgress) xhr.upload.addEventListener('progress', (e) => { if (e.lengthComputable) onProgress(e.loaded); });
      xhr.addEventListener('load', () => {
        let data = null;
        try { data = JSON.parse(xhr.responseText); } catch (_) { /* not JSON */ }
        resolve({ status: xhr.status, etag: xhr.getResponseHeader('ETag'), data });
      });
      xhr.addEventListener('error', () => resolve({ status: 0 }));
      xhr.addEventListener('abort', () => resolve({ status: 0 }));
      xhr.send(body);
    });
  }

  async function viaServer(file, ui) {
    const fd = new FormData();
    fd.append('file', file, file.name || 'pasted');
    const r = await send('POST', 'api/files', { 'X-CSRF-Token': OGARI.csrf, Accept: 'application/json' }, fd,
      (n) => ui.progress(n / file.size));
    if (r.status === 200 && r.data) return r.data;
    throw new Error((r.data && r.data.error && r.data.error.message) || ('failed (HTTP ' + r.status + ')'));
  }

  async function viaBucket(original, ui) {
    const file = await cleaned(original);
    let init;
    try {
      init = await api('POST', 'api/files/direct', { name: file.name || 'pasted', size: file.size, type: file.type || null });
    } catch (e) {
      if (e.code === 'direct_disabled' || e.code === 'session_required') throw FALLBACK;
      throw e;
    }
    active.add(init.id);
    try {
      if (!init.multipart) {
        const r = await send('PUT', init.url, init.headers, file, (n) => ui.progress(n / file.size));
        if (r.status === 0) throw FALLBACK;
        if (r.status < 200 || r.status >= 300) throw new Error('storage refused the upload (HTTP ' + r.status + ')');
        return await api('POST', 'api/files/direct/' + init.id + '/complete', {});
      }
      return await multipart(file, init, ui);
    } catch (e) {
      api('DELETE', 'api/files/direct/' + init.id).catch(() => { /* the server sweeps it later */ });
      throw e;
    } finally {
      active.delete(init.id);
    }
  }

  async function multipart(file, init, ui) {
    const { partSize, parts } = init.multipart;
    const urls = new Map(init.multipart.urls.map((u) => [u.n, u.url]));
    const sent = new Map(); // part number -> bytes uploaded so far
    const etags = [];
    const report = () => ui.progress(Array.from(sent.values()).reduce((a, b) => a + b, 0) / file.size);
    let next = 1;
    let firstAnswered = false;

    async function urlFor(n) {
      if (!urls.has(n)) {
        const want = [];
        for (let i = n; i <= parts && want.length < 50; i++) if (!urls.has(i)) want.push(i);
        const r = await api('POST', 'api/files/direct/' + init.id + '/parts', { parts: want });
        r.urls.forEach((u) => urls.set(u.n, u.url));
      }
      return urls.get(n);
    }

    async function worker() {
      while (next <= parts) {
        const n = next++;
        const blob = file.slice((n - 1) * partSize, Math.min(n * partSize, file.size));
        let r = { status: 0 };
        for (let attempt = 0; attempt < 3; attempt++) {
          r = await send('PUT', await urlFor(n), {}, blob, (b) => { sent.set(n, b); report(); });
          if (r.status >= 200 && r.status < 300) break;
          if (r.status === 0 && !firstAnswered) throw FALLBACK; // CORS/network before anything worked
        }
        if (r.status < 200 || r.status >= 300) throw new Error('part ' + n + ' failed (HTTP ' + r.status + ')');
        if (!r.etag) throw new Error('the storage did not expose ETag (check the bucket CORS rule)');
        firstAnswered = true;
        sent.set(n, blob.size); report();
        etags.push({ n, etag: r.etag });
      }
    }
    await Promise.all([worker(), worker(), worker()]);
    return api('POST', 'api/files/direct/' + init.id + '/complete', { parts: etags });
  }

  async function upload(file) {
    const ui = row(file);
    try {
      if (direct) {
        try { ui.done(await viaBucket(file, ui)); return; } catch (e) {
          if (e === FALLBACK) useServer();
          else if (e !== VIA_SERVER) throw e;
        }
      }
      ui.done(await viaServer(file, ui));
    } catch (e) {
      ui.fail(e.message || 'upload failed');
    }
  }

  // Leaving mid-upload: tell the server so it can clean up at once (best effort).
  window.addEventListener('pagehide', () => {
    active.forEach((id) => {
      fetch('api/files/direct/' + id, { method: 'DELETE', keepalive: true, credentials: 'same-origin',
        headers: { 'X-CSRF-Token': OGARI.csrf } }).catch(() => {});
    });
  });

  async function uploadAll(files) {
    const list = Array.from(files);
    for (let i = 0; i < list.length; i += 3) await Promise.all(list.slice(i, i + 3).map(upload));
    page = 1; refresh(); refreshQuota();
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
