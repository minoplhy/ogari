// SPDX-License-Identifier: MIT
'use strict';
(async () => {
  const { api, el, toast, fmtBytes, fmtDate } = OGARI;
  const me = await OGARI.init();
  if (!me.user.is_admin) { location.href = 'files'; return; }
  const out = document.getElementById('result');
  const uploadsBox = document.getElementById('uploads');

  function renderUploads(u) {
    if (!u) return;
    const items = [
      el('dt', { text: 'Dashboard uploads' }),
      el('dd', { text: u.mode === 'direct' ? 'direct (browser → bucket)' : 'through the server' }),
      el('dt', { text: 'Thumbnails stored' }),
      el('dd', { text: u.thumbStorage === 'local' ? 'locally (served by the panel)' : 'in the bucket' }),
    ];
    if (u.mode === 'direct') items.push(el('dt', { text: 'Direct uploads in progress' }), el('dd', { text: String(u.inProgress) }));
    const parts = [el('div', { class: 'card' }, el('dl', { class: 'kv' }, ...items))];
    if (u.mode === 'direct' && u.corsProblem) {
      parts.push(el('div', { class: 'msg warn', text: 'Direct uploads are not possible yet: ' + u.corsProblem +
        '. Dashboard uploads fall back to the server until the bucket CORS rule is added (see docs/deploy.md).' }));
    }
    uploadsBox.replaceChildren(...parts);
  }

  function list(title, items, fmt) {
    if (!items || !items.length) return null;
    return el('div', { class: 'card' }, el('h2', { text: title + ' (' + items.length + ')' }),
      el('ul', { class: 'small mono' }, ...items.slice(0, 200).map((i) => el('li', { text: fmt(i) }))),
      items.length > 200 ? el('p', { class: 'muted small', text: '…and ' + (items.length - 200) + ' more (use ogari reconcile --json)' }) : null);
  }

  function render(r) {
    if (!r) { out.replaceChildren(el('p', { class: 'muted', text: 'No check has run yet.' })); return; }
    document.getElementById('when').textContent = 'Last check: ' + fmtDate(r.generated_at);
    const danglingLocal = r.dangling_local_thumbnails || [];
    const clean = !r.missing.length && !r.size_mismatches.length && !r.orphans.length && !r.dangling_thumbnails.length && !danglingLocal.length && !r.missing_thumbnails.length && !r.quarantine_unmapped.length;
    const parts = [
      el('div', { class: 'msg ' + (clean ? 'ok' : 'warn'), text: clean ? 'Bucket and database match.' : 'Problems found — see below.' }),
      el('div', { class: 'card' }, el('dl', { class: 'kv' },
        el('dt', { text: 'Objects in bucket' }), el('dd', { text: String(r.bucket_objects) }),
        el('dt', { text: 'Files in database' }), el('dd', { text: String(r.db_files) }),
        el('dt', { text: 'Mapped' }), el('dd', { text: String(r.mapped) }),
        el('dt', { text: 'Thumbnails' }), el('dd', { text: r.thumbnails + ' in bucket, ' + (r.local_thumbnails || 0) + ' local (files without: ' + r.files_without_thumbnail + ')' }),
        ...Object.entries(r.legacy || {}).flatMap(([k, v]) => [el('dt', { text: 'Legacy ' + k }), el('dd', { text: v + ' (left over from chibisafe v7)' })]))),
    ];
    if (r.versions && (r.versions.noncurrent_versions || r.versions.delete_markers)) {
      parts.push(el('div', { class: 'msg warn', text: 'The bucket keeps old file versions (' + r.versions.noncurrent_versions + ' non-current, ' + r.versions.delete_markers + ' delete markers in a sample). Deleted files are only hidden — set the B2 lifecycle rule to "Keep only the last version".' }));
    }
    parts.push(
      list('Missing objects (row without object)', r.missing, (x) => x),
      list('Size mismatches', r.size_mismatches, (x) => x.key + ': db ' + fmtBytes(x.db_size) + ', bucket ' + fmtBytes(x.bucket_size)),
      list('Orphans (object without row)', r.orphans, (x) => x.key + ' — ' + fmtBytes(x.size)),
      list('Unmapped quarantine objects', r.quarantine_unmapped, (x) => x.key),
      list('Dangling thumbnails (bucket)', r.dangling_thumbnails, (x) => x),
      list('Dangling thumbnails (local)', danglingLocal, (x) => x),
      list('Files whose thumbnail is missing', r.missing_thumbnails, (x) => x));
    out.replaceChildren(...parts.filter(Boolean));
  }

  try {
    const r = await api('GET', 'api/admin/storage');
    renderUploads(r.uploads); render(r.report);
  } catch (e) { toast(e.message, 'error'); }
  const btn = document.getElementById('run');
  btn.addEventListener('click', async () => {
    btn.disabled = true; btn.textContent = 'Checking…';
    try {
      const r = await api('POST', 'api/admin/storage/check');
      renderUploads(r.uploads); render(r.report);
    } catch (e) { toast(e.message, 'error'); }
    btn.disabled = false; btn.textContent = 'Run check now';
  });
})();
