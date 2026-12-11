// SPDX-License-Identifier: MIT
// @ts-check
// Uploads: picker, drop anywhere on the page, paste; one progress row per file.
//
// Direct mode: the browser sends bytes straight to the bucket with presigned URLs
// (multipart for big files). If the bucket refuses (no CORS rule yet) or the server says
// no, everything falls back to uploading through the server, once per page load.

import { api, session } from '../../core/api.js';
import { el } from '../../core/dom.js';
import { icon } from '../../core/icons.js';
import { detect, strip } from '../../core/strip.js';
import { copy } from '../../ui/clipboard.js';
import { toast } from '../../ui/toast.js';

const FALLBACK = new Error('fallback');
// This one file goes through the server (which strips it), without disabling direct mode.
const VIA_SERVER = new Error('via-server');
// Strip in the browser up to this size; bigger images go to the server, which streams.
const STRIP_IN_BROWSER_MAX = 512 * 1024 * 1024;
const PARALLEL_FILES = 3;
const PARALLEL_PARTS = 3;

/**
 * @param {{ me: import('../../core/types.js').Me, progressList: HTMLElement, onFinished: () => void }} o
 * @returns {{ pick: () => void }}
 */
export function initUploads(o) {
  const me = o.me;
  let direct = me.uploadMode === 'direct' && !!me.directReady;
  let fallbackShown = false;
  /** direct uploads in flight, cancelled on page leave @type {Set<string>} */
  const active = new Set();

  function useServer() {
    direct = false;
    if (!fallbackShown) {
      fallbackShown = true;
      toast('Direct upload unavailable, uploading through the server');
    }
  }

  // Strip image metadata in the browser before a direct upload (same result as the server).
  /** @param {File} file @returns {Promise<File>} */
  async function cleaned(file) {
    if (!me.stripMetadata) return file;
    const head = new Uint8Array(await file.slice(0, 12).arrayBuffer());
    if (!detect(head)) return file;
    if (file.size > STRIP_IN_BROWSER_MAX) throw VIA_SERVER;
    let out;
    try {
      out = strip(new Uint8Array(await file.arrayBuffer()));
    } catch (_) {
      throw VIA_SERVER; // broken image: let the server decide (it rejects or strips)
    }
    return out ? new File([out], file.name, { type: file.type, lastModified: file.lastModified }) : file;
  }

  /** @param {File} file */
  function progressRow(file) {
    const name = file.name || 'pasted file';
    const bar = /** @type {HTMLProgressElement} */ (el('progress', { max: 100, value: 0, 'aria-label': 'Uploading ' + name }));
    const status = el('span', { class: 'status', text: 'Uploading…' });
    const li = el('li', {}, el('span', { class: 'name', text: name }), status, bar);
    o.progressList.prepend(li);
    while (o.progressList.children.length > 20) /** @type {Element} */ (o.progressList.lastElementChild).remove();
    return {
      progress: (/** @type {number} */ frac) => { bar.value = Math.min(100, frac * 100); },
      done: (/** @type {{ url: string }} */ data) => {
        bar.value = 100;
        li.classList.add('done');
        status.replaceChildren(el('a', { href: data.url, target: '_blank', rel: 'noopener', text: data.url }),
          el('button', { class: 'mini', type: 'button', 'aria-label': 'Copy link to ' + name, onclick: () => copy(data.url, 'Link copied') }, icon('copy')));
      },
      fail: (/** @type {string} */ message) => {
        li.classList.add('failed');
        status.replaceChildren(icon('alert'), el('span', { text: message }));
      },
    };
  }

  /**
   * One XHR, so upload progress is visible. Status 0 means the request never got an
   * answer (network or CORS refusal).
   * @param {string} method @param {string} url @param {Record<string, string>} headers
   * @param {Blob | FormData} body @param {(loaded: number) => void} [onProgress]
   * @returns {Promise<{ status: number, etag?: string | null, data?: any }>}
   */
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

  /** @param {File} file @param {ReturnType<typeof progressRow>} ui */
  async function viaServer(file, ui) {
    const fd = new FormData();
    fd.append('file', file, file.name || 'pasted');
    const r = await send('POST', 'api/files', { 'X-CSRF-Token': session.csrf || '', Accept: 'application/json' }, fd,
      (n) => ui.progress(n / file.size));
    if (r.status === 200 && r.data) return r.data;
    throw new Error((r.data && r.data.error && r.data.error.message) || ('failed (HTTP ' + r.status + ')'));
  }

  /** @param {File} original @param {ReturnType<typeof progressRow>} ui */
  async function viaBucket(original, ui) {
    const file = await cleaned(original);
    let init;
    try {
      init = await api('POST', 'api/files/direct', { name: file.name || 'pasted', size: file.size, type: file.type || null });
    } catch (e) {
      const code = /** @type {{ code?: string }} */ (e).code;
      if (code === 'direct_disabled' || code === 'session_required') throw FALLBACK;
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

  /** @param {File} file @param {any} init @param {ReturnType<typeof progressRow>} ui */
  async function multipart(file, init, ui) {
    const { partSize, parts } = init.multipart;
    /** @type {Map<number, string>} */
    const urls = new Map(init.multipart.urls.map((/** @type {{ n: number, url: string }} */ u) => [u.n, u.url]));
    /** part number -> bytes uploaded so far @type {Map<number, number>} */
    const sent = new Map();
    /** @type {{ n: number, etag: string }[]} */
    const etags = [];
    const report = () => ui.progress(Array.from(sent.values()).reduce((a, b) => a + b, 0) / file.size);
    let next = 1;
    let firstAnswered = false;

    /** @param {number} n */
    async function urlFor(n) {
      if (!urls.has(n)) {
        const want = [];
        for (let i = n; i <= parts && want.length < 50; i++) if (!urls.has(i)) want.push(i);
        const r = await api('POST', 'api/files/direct/' + init.id + '/parts', { parts: want });
        r.urls.forEach((/** @type {{ n: number, url: string }} */ u) => urls.set(u.n, u.url));
      }
      return /** @type {string} */ (urls.get(n));
    }

    async function worker() {
      while (next <= parts) {
        const n = next++;
        const blob = file.slice((n - 1) * partSize, Math.min(n * partSize, file.size));
        let r = { status: 0, etag: /** @type {string | null | undefined} */ (null) };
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
    await Promise.all(Array.from({ length: PARALLEL_PARTS }, worker));
    return api('POST', 'api/files/direct/' + init.id + '/complete', { parts: etags });
  }

  /** @param {File} file */
  async function upload(file) {
    const ui = progressRow(file);
    try {
      if (direct) {
        try { ui.done(await viaBucket(file, ui)); return; } catch (e) {
          if (e === FALLBACK) useServer();
          else if (e !== VIA_SERVER) throw e;
        }
      }
      ui.done(await viaServer(file, ui));
    } catch (e) {
      ui.fail((e instanceof Error && e.message) || 'upload failed');
    }
  }

  /** @param {FileList | File[]} files */
  async function uploadAll(files) {
    const list = Array.from(files);
    for (let i = 0; i < list.length; i += PARALLEL_FILES) await Promise.all(list.slice(i, i + PARALLEL_FILES).map(upload));
    o.onFinished();
  }

  // Leaving mid-upload: tell the server so it can clean up at once (best effort).
  window.addEventListener('pagehide', () => {
    active.forEach((id) => {
      fetch('api/files/direct/' + id, { method: 'DELETE', keepalive: true, credentials: 'same-origin',
        headers: { 'X-CSRF-Token': session.csrf || '' } }).catch(() => {});
    });
  });

  // Picker.
  const picker = /** @type {HTMLInputElement} */ (el('input', { type: 'file', multiple: true, hidden: true }));
  document.body.append(picker);
  picker.addEventListener('change', () => { if (picker.files && picker.files.length) uploadAll(picker.files); picker.value = ''; });

  // Drop anywhere on the page.
  /** @param {DragEvent} e */
  const hasFiles = (e) => !!e.dataTransfer && Array.from(e.dataTransfer.types || []).includes('Files');
  let dragDepth = 0;
  document.addEventListener('dragenter', (e) => { if (!hasFiles(e)) return; dragDepth++; document.body.classList.add('dragging'); });
  document.addEventListener('dragleave', (e) => {
    if (!hasFiles(e)) return;
    dragDepth = Math.max(0, dragDepth - 1);
    if (!dragDepth) document.body.classList.remove('dragging');
  });
  document.addEventListener('dragover', (e) => { if (hasFiles(e)) e.preventDefault(); });
  document.addEventListener('drop', (e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    dragDepth = 0;
    document.body.classList.remove('dragging');
    const files = e.dataTransfer && e.dataTransfer.files;
    if (files && files.length) uploadAll(files);
  });

  // Paste (not while typing in a field).
  document.addEventListener('paste', (e) => {
    if (e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement || !e.clipboardData) return;
    const files = Array.from(e.clipboardData.items).filter((i) => i.kind === 'file')
      .map((i) => i.getAsFile()).filter((f) => f !== null);
    if (files.length) uploadAll(/** @type {File[]} */ (files));
  });

  return { pick: () => picker.click() };
}
