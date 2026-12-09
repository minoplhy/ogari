// SPDX-License-Identifier: MIT
// OGARI shared helpers. All URLs are relative to <base href>, so the panel works
// under any sub-path. DOM is built with textContent only (never innerHTML with data).
'use strict';

const OGARI = (() => {
  let csrf = null;
  let me = null;

  // opts: { signal, priority } (priority is a hint: 'high' | 'low'; ignored if unsupported)
  async function api(method, path, body, opts) {
    const headers = { Accept: 'application/json' };
    const init = { method, headers, credentials: 'same-origin' };
    if (opts && opts.signal) init.signal = opts.signal;
    if (opts && opts.priority) init.priority = opts.priority;
    if (body instanceof FormData) {
      init.body = body;
    } else if (body !== undefined) {
      headers['Content-Type'] = 'application/json';
      init.body = JSON.stringify(body);
    }
    if (csrf && method !== 'GET') headers['X-CSRF-Token'] = csrf;
    const res = await fetch(path, init);
    let data = null;
    try { data = await res.json(); } catch (_) { data = null; }
    if (!res.ok) {
      const err = new Error((data && data.error && data.error.message) || ('HTTP ' + res.status));
      err.status = res.status;
      err.code = data && data.error && data.error.code;
      throw err;
    }
    return data;
  }

  function el(tag, attrs, ...children) {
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
      if (c === null || c === undefined || c === false) continue;
      e.append(c instanceof Node ? c : document.createTextNode(String(c)));
    }
    return e;
  }

  function toast(msg, kind) {
    const t = el('div', { class: 'toast' + (kind === 'error' ? ' error' : ''), role: 'status', text: msg });
    document.body.append(t);
    setTimeout(() => t.remove(), kind === 'error' ? 6000 : 3000);
  }

  function fmtBytes(n) {
    if (n === null || n === undefined) return '';
    const u = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];
    let i = 0; let v = Number(n);
    while (v >= 1024 && i < u.length - 1) { v /= 1024; i++; }
    return i === 0 ? v + ' B' : v.toFixed(1) + ' ' + u[i];
  }

  function fmtDate(ts) {
    if (!ts) return '—';
    return new Date(ts * 1000).toLocaleString();
  }

  async function copy(text) {
    try { await navigator.clipboard.writeText(text); toast('Copied'); }
    catch (_) { window.prompt('Copy:', text); }
  }

  function download(filename, text) {
    const url = URL.createObjectURL(new Blob([text], { type: 'application/octet-stream' }));
    const a = el('a', { href: url, download: filename });
    document.body.append(a); a.click(); a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }

  function param(name) {
    return new URLSearchParams(location.search).get(name);
  }

  function setupNav() {
    const page = document.body.dataset.page;
    document.querySelectorAll('.top nav a').forEach((a) => {
      if (a.getAttribute('href') === page) a.classList.add('active');
    });
    if (me && me.user.is_admin) document.querySelectorAll('.admin-only').forEach((x) => { x.hidden = false; });
    const who = document.getElementById('who');
    if (who && me) who.textContent = me.user.username;
    const lo = document.getElementById('logout');
    if (lo) lo.addEventListener('click', async () => {
      try { await api('POST', 'api/auth/logout'); } catch (_) { /* ignore */ }
      location.href = 'login';
    });
  }

  // Load the current user; redirect to login (or the forced password page).
  async function init() {
    try {
      me = await api('GET', 'api/me');
    } catch (e) {
      if (e.status === 401 || e.status === 403) location.href = 'login';
      throw e;
    }
    csrf = me.csrf;
    if (me.user.must_change_password && document.body.dataset.page !== 'password') {
      location.href = 'password';
      throw new Error('password change required');
    }
    setupNav();
    return me;
  }

  function pager(container, page, perPage, total, go) {
    container.replaceChildren();
    const pages = Math.max(1, Math.ceil(total / perPage));
    if (pages <= 1) return;
    container.append(
      el('button', { class: 'ghost small', disabled: page <= 1, onclick: () => go(page - 1), text: '‹ Prev' }),
      el('span', { class: 'muted small', text: page + ' / ' + pages }),
      el('button', { class: 'ghost small', disabled: page >= pages, onclick: () => go(page + 1), text: 'Next ›' }),
    );
  }

  function debounce(fn, ms) {
    let t;
    return (...a) => { clearTimeout(t); t = setTimeout(() => fn(...a), ms); };
  }

  return {
    api, el, toast, fmtBytes, fmtDate, copy, download, param, init, pager, debounce,
    get me() { return me; },
    get csrf() { return csrf; },
    set csrf(v) { csrf = v; },
  };
})();
