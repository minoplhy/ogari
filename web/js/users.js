// SPDX-License-Identifier: MIT
'use strict';
(async () => {
  const { api, el, toast, fmtBytes } = OGARI;
  const me = await OGARI.init();
  if (!me.user.is_admin) { location.href = 'files'; return; }
  const secret = document.getElementById('secret');

  function showSecret(text, value) {
    secret.replaceChildren(text, el('code', { class: 'secret', text: value }));
    secret.hidden = false;
  }

  const UNITS = [['T', 1024 ** 4], ['G', 1024 ** 3], ['M', 1024 ** 2], ['K', 1024]];

  function parseSize(s) {
    const m = /^\s*(\d+(?:\.\d+)?)\s*([kmgt]?)i?b?\s*$/i.exec(s);
    if (!m) return null;
    const unit = UNITS.find(([u]) => u === m[2].toUpperCase());
    return Math.round(Number(m[1]) * (unit ? unit[1] : 1));
  }

  // Exact, re-parseable quota text: 10G, 500M, or plain bytes.
  function quotaText(n) {
    if (n === null) return '';
    if (n === 0) return '0';
    const unit = UNITS.find(([, size]) => n % size === 0);
    return unit ? (n / unit[1]) + unit[0] : String(n);
  }

  async function patch(id, body) {
    try { await api('PATCH', 'api/admin/users/' + id, body); load(); } catch (e) { toast(e.message, 'error'); }
  }

  function row(u, defQuota) {
    const quota = el('input', { type: 'text', placeholder: 'default', value: quotaText(u.quota_bytes) });
    quota.addEventListener('change', () => {
      const v = quota.value.trim();
      if (v === '') return patch(u.id, { quota: null });
      const n = parseSize(v);
      if (n === null) { toast('Bad size, use e.g. 10G', 'error'); return; }
      patch(u.id, { quota: n });
    });
    const limit = u.quota_bytes === null ? defQuota : u.quota_bytes;
    return el('tr', {},
      el('td', {}, el('strong', { text: u.username }), u.must_change_password ? el('span', { class: 'badge warn tag', text: 'temp password' }) : null),
      el('td', { class: 'small' }, fmtBytes(u.used_bytes) + (limit ? ' / ' + fmtBytes(limit) : ''), el('div', { class: 'muted', text: u.file_count + ' files · ' + u.link_count + ' links' })),
      el('td', {}, quota),
      el('td', { class: 'small' }, (u.has_password ? 'password' : 'no password') + (u.identity_count ? ' + ' + u.identity_count + ' SSO' : '')),
      el('td', {},
        el('label', { class: 'check' }, (() => { const c = el('input', { type: 'checkbox' }); c.checked = u.is_admin; c.addEventListener('change', () => patch(u.id, { isAdmin: c.checked })); return c; })(), 'admin'),
        el('label', { class: 'check' }, (() => { const c = el('input', { type: 'checkbox' }); c.checked = u.enabled; c.addEventListener('change', () => patch(u.id, { enabled: c.checked })); return c; })(), 'enabled')),
      el('td', {}, el('button', { class: 'ghost small', type: 'button', text: 'Reset password', onclick: async () => {
        if (!window.confirm('Reset the password of ' + u.username + '? They will be logged out.')) return;
        try { const r = await api('POST', 'api/admin/users/' + u.id + '/reset'); showSecret('Temporary password for ' + u.username + ': ', r.tempPassword); load(); }
        catch (e) { toast(e.message, 'error'); }
      } })));
  }

  async function load() {
    try {
      const r = await api('GET', 'api/admin/users');
      document.getElementById('defQuota').textContent = r.defaultQuota ? fmtBytes(r.defaultQuota) : 'unlimited';
      document.getElementById('rows').replaceChildren(...r.users.map((u) => row(u, r.defaultQuota)));
    } catch (e) { toast(e.message, 'error'); }
  }

  document.getElementById('create').addEventListener('submit', async (ev) => {
    ev.preventDefault();
    try {
      const r = await api('POST', 'api/admin/users', { username: document.getElementById('username').value, isAdmin: document.getElementById('isAdmin').checked });
      showSecret('Created ' + r.username + '. Temporary password (shown once): ', r.tempPassword);
      ev.target.reset();
      load();
    } catch (e) { toast(e.message, 'error'); }
  });
  load();
})();
