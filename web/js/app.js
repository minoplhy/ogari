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

  // Numbered pager: ‹ 1 … 4 5 [6] 7 8 … 20 ›. Pages are real links (hrefFor), so
  // middle-click / open in new tab work; a plain click calls go(n) without a reload.
  function pager(container, page, perPage, total, go, hrefFor) {
    container.replaceChildren();
    const pages = Math.max(1, Math.ceil(total / perPage));
    if (pages <= 1) return;
    container.setAttribute('role', 'navigation');
    container.setAttribute('aria-label', 'Pages');
    const link = (n, text, label) => {
      if (n < 1 || n > pages) return el('span', { class: 'pg disabled', 'aria-hidden': 'true', text });
      if (n === page && !label) return el('span', { class: 'pg current', 'aria-current': 'page', text });
      const a = el('a', { class: 'pg', href: hrefFor(n), 'aria-label': label, text });
      a.addEventListener('click', (e) => {
        if (e.button !== 0 || e.ctrlKey || e.metaKey || e.shiftKey || e.altKey) return;
        e.preventDefault();
        go(n);
      });
      return a;
    };
    const nums = new Set([1, pages]);
    for (let i = page - 2; i <= page + 2; i++) if (i >= 1 && i <= pages) nums.add(i);
    const sorted = Array.from(nums).sort((a, b) => a - b);
    const items = [link(page - 1, '‹', 'Previous page')];
    sorted.forEach((n, i) => {
      const gap = i ? n - sorted[i - 1] : 1;
      if (gap === 2) items.push(link(n - 1, String(n - 1)));
      else if (gap > 2) items.push(el('span', { class: 'pg gap', text: '…' }));
      items.push(link(n, String(n)));
    });
    items.push(link(page + 1, '›', 'Next page'));
    if (pages > 7) {
      const jump = el('input', { type: 'number', min: 1, max: pages, class: 'jump', placeholder: 'Page', 'aria-label': 'Go to page' });
      jump.addEventListener('keydown', (e) => {
        if (e.key !== 'Enter') return;
        const n = Math.min(pages, Math.max(1, parseInt(jump.value, 10) || page));
        if (n !== page) go(n);
      });
      items.push(jump);
    }
    container.append(...items);
  }

  const PAGE_SIZES = [24, 48, 96, 192];

  // List state kept in the URL (?page=&per_page=&q=&all=), so a refresh, Back/Forward
  // and shared links land on the exact page. Shared by the Files and Links pages.
  // o: { per, key, admin, search, all, perSelect, top, load }
  function listView(o) {
    const s = { page: 1, per: o.per, q: '', all: false };
    const int = (v) => { const n = parseInt(v, 10); return Number.isFinite(n) && n > 0 ? n : null; };
    const stored = () => { try { return int(localStorage.getItem(o.key)); } catch (_) { return null; } };

    function sizes() {
      const list = PAGE_SIZES.includes(s.per) ? PAGE_SIZES : [...PAGE_SIZES, s.per].sort((a, b) => a - b);
      o.perSelect.replaceChildren(...list.map((n) => el('option', { value: n, text: n + ' per page' })));
      o.perSelect.value = String(s.per);
    }
    function fromUrl() {
      const p = new URLSearchParams(location.search);
      s.page = int(p.get('page')) || 1;
      s.per = int(p.get('per_page')) || stored() || o.per;
      s.q = (p.get('q') || '').trim();
      s.all = !!o.admin && p.get('all') === '1';
      o.search.value = s.q;
      o.all.checked = s.all;
      sizes();
    }
    // Page query without default values, so a plain page URL stays clean.
    function href(page) {
      const q = new URLSearchParams();
      if (s.q) q.set('q', s.q);
      if (s.all) q.set('all', '1');
      if (s.per !== o.per) q.set('per_page', s.per);
      if (page > 1) q.set('page', page);
      const qs = q.toString();
      return location.pathname + (qs ? '?' + qs : '');
    }
    function write(push) {
      const url = href(s.page);
      if (url === location.pathname + location.search) return;
      history[push ? 'pushState' : 'replaceState'](null, '', url);
    }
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
      const n = int(o.perSelect.value) || o.per;
      const firstItem = (s.page - 1) * s.per; // keep the first visible item in view
      s.per = n;
      s.page = Math.floor(firstItem / n) + 1;
      try { localStorage.setItem(o.key, String(n)); } catch (_) { /* private mode */ }
      write(false);
      o.load();
    });
    window.addEventListener('popstate', () => { fromUrl(); o.load(); });
    fromUrl();

    return {
      state: s,
      first,
      // API query for page p (default: the current page).
      query(p) {
        const q = new URLSearchParams({ page: p || s.page, per_page: s.per });
        if (s.q) q.set('q', s.q);
        if (s.all) q.set('all', '1');
        return q;
      },
      // Check a list response. Returns false when it moved to another page instead
      // (past the end after deletions, or an old link): the caller skips rendering.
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
      pager(container, r) { pager(container, r.page, r.per_page, r.total, go, href); },
    };
  }

  function debounce(fn, ms) {
    let t;
    return (...a) => { clearTimeout(t); t = setTimeout(() => fn(...a), ms); };
  }

  return {
    api, el, toast, fmtBytes, fmtDate, copy, download, param, init, pager, listView, debounce,
    get me() { return me; },
    get csrf() { return csrf; },
    set csrf(v) { csrf = v; },
  };
})();
