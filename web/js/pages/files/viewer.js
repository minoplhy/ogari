// SPDX-License-Identifier: MIT
// @ts-check
// The file detail card: large preview, details, rename, and the manage actions.
// ←/→ and swipes move through the current page; #file=<name> reopens it after a reload.

import { api } from '../../core/api.js';
import { el, inlineList, uid } from '../../core/dom.js';
import { icon } from '../../core/icons.js';
import { fmtBytes, fmtDate, fmtDuration, fmtRel } from '../../core/format.js';
import { copy } from '../../ui/clipboard.js';
import { busy } from '../../ui/forms.js';
import { toast, toastError } from '../../ui/toast.js';
import { badges } from './grid.js';
import { KIND_ICON, canThumbnail, extOf, kindOf } from './kinds.js';

/** @typedef {import('../../core/types.js').FileItem} FileItem */

const SOURCES = { upload: 'Upload', v6: 'chibisafe v6 import', adopted: 'Adopted by reconcile' };

/**
 * @param {{
 *   items: () => FileItem[],                       files on the current page
 *   tileButton: (name: string) => HTMLElement | null,
 *   isAdmin: boolean,
 *   remove: (names: string[]) => Promise<boolean>, asks first; true when deleted
 *   refresh: () => void,                           reload the page list
 * }} o
 */
export function createViewer(o) {
  const ui = build(o.isAdmin);
  document.body.append(ui.dialog);

  let index = -1;
  /** @type {FileItem | null} */
  let file = null;
  /** @type {HTMLElement | null} */
  let opener = null;
  let stageToken = 0;
  /** @type {string | null} after a delete: the file to show next */
  let pendingName = null;
  /** filled in once the media reports its size */
  const dims = { row: el('div'), dd: el('dd'), summary: el('span') };

  const current = () => /** @type {FileItem} */ (file);

  function setHash(/** @type {string | null} */ name) {
    const base = location.pathname + location.search;
    history.replaceState(history.state, '', name ? base + '#file=' + encodeURIComponent(name) : base);
  }

  // --- details ---------------------------------------------------------------------
  function renderName() {
    const f = current();
    ui.nameRow.replaceChildren(el('h2', { id: ui.titleId, text: f.original }),
      el('button', { class: 'mini', type: 'button', 'aria-label': 'Rename', title: 'Rename', onclick: editName }, icon('edit')));
  }

  function editName() {
    const f = current();
    const inputId = uid('name'); const hintId = uid('hint');
    const input = /** @type {HTMLInputElement} */ (el('input', { id: inputId, type: 'text', maxlength: 255, value: f.original, 'aria-describedby': hintId, required: true }));
    const save = el('button', { class: 'btn', type: 'submit', text: 'Save' });
    const form = el('form', {},
      el('label', { class: 'sr-only', for: inputId, text: 'Display name' }),
      el('div', { class: 'row' }, input, save),
      el('small', { class: 'hint', id: hintId, text: 'Only you see this name. The public link keeps the generated name.' }));
    const backToTitle = () => { renderName(); /** @type {HTMLElement} */ (ui.nameRow.querySelector('button')).focus(); };
    input.addEventListener('keydown', (e) => {
      if (e.key !== 'Escape') return;
      e.preventDefault(); e.stopPropagation(); // keep the dialog open
      backToTitle();
    });
    form.addEventListener('submit', async (e) => {
      e.preventDefault();
      const name = input.value.trim();
      if (!name || name === f.original) { backToTitle(); return; }
      await busy(save, async () => {
        try {
          await api('PATCH', 'api/files/' + encodeURIComponent(f.name), { original: name });
          f.original = name;
          fillInfo();
          toast('Renamed');
          backToTitle();
          o.refresh();
        } catch (err) { toastError(err); }
      });
    });
    ui.nameRow.replaceChildren(form);
    input.focus(); input.select();
  }

  /** @param {string} label @param {...any} value */
  const row = (label, ...value) => el('div', {}, el('dt', { text: label }), el('dd', {}, ...value));

  function fillInfo() {
    const f = current();
    const count = o.items().length;
    ui.headTitle.textContent = f.original;
    ui.pos.textContent = (index + 1) + ' / ' + count;
    /** @type {HTMLButtonElement} */ (ui.prev).disabled = index <= 0;
    /** @type {HTMLButtonElement} */ (ui.next).disabled = index >= count - 1;
    renderName();
    dims.summary = el('span', { hidden: true });
    ui.summary.replaceChildren(inlineList(extOf(f).toUpperCase(), fmtBytes(f.size), dims.summary));
    ui.badges.replaceChildren(...badges(f, false));
    dims.dd = el('dd');
    dims.row = el('div', { hidden: true }, el('dt', { text: kindOf(f) === 'video' ? 'Resolution' : 'Dimensions' }), dims.dd);
    ui.details.replaceChildren(
      row('Uploaded', fmtRel(f.created_at), el('span', { class: 'sub', text: fmtDate(f.created_at) })),
      row('Size', fmtBytes(f.size), el('span', { class: 'sub', text: Number(f.size).toLocaleString() + ' bytes' })),
      dims.row,
      row('Type', f.type || 'unknown'),
      row('Public name', el('span', { class: 'mono', text: f.name })),
      row('Owner', f.username),
      row('Source', /** @type {Record<string, string>} */ (SOURCES)[f.source] || f.source || '—'));
    /** @type {HTMLInputElement} */ (ui.link).value = f.url;
    ui.open.setAttribute('href', f.url);
    ui.download.setAttribute('href', f.url);
    ui.download.setAttribute('download', f.original);
    ui.copy.setAttribute('aria-label', 'Copy link to ' + f.original);
    ui.regen.hidden = f.quarantined || !canThumbnail(f);
    ui.quarTitle.textContent = f.quarantined ? 'Release from quarantine' : 'Quarantine';
    ui.quarHint.textContent = f.quarantined ? 'Make it visible to the owner again' : 'Hide it from the owner and from old links';
  }

  /** @param {number} w @param {number} h @param {number} [duration] */
  function setDims(w, h, duration) {
    if (!w || !h) return;
    const size = w.toLocaleString() + ' × ' + h.toLocaleString();
    dims.dd.replaceChildren(inlineList(size + ' px', duration ? fmtDuration(duration) : null));
    dims.row.hidden = false;
    dims.summary.textContent = size;
    dims.summary.hidden = false;
  }
  /** @param {number} duration */
  function setDuration(duration) {
    if (!Number.isFinite(duration)) return;
    dims.dd.textContent = fmtDuration(duration);
    /** @type {HTMLElement} */ (dims.row.firstChild).textContent = 'Length';
    dims.row.hidden = false;
  }

  // --- preview ---------------------------------------------------------------------
  function clearStage() {
    stageToken++;
    ui.stage.classList.remove('actual');
    Array.from(ui.stage.children).forEach((c) => { if (c !== ui.prev && c !== ui.next) c.remove(); });
  }
  /** @param {FileItem} f @param {string} [text] */
  const noPreview = (f, text) => el('div', { class: 'nopreview' }, icon(KIND_ICON[kindOf(f)]),
    el('div', {}, el('strong', { text: text || 'No preview for this type' }), el('div', { class: 'small', text: f.type || '' })));

  function loadStage() {
    clearStage();
    const f = current();
    const token = stageToken;
    const live = () => token === stageToken; // false once another file is shown
    const note = (/** @type {string} */ t) => ui.stage.append(el('div', { class: 'note', text: t }));
    switch (kindOf(f)) {
      case 'image': {
        // The thumbnail shows at once (blurred) while the original loads.
        const img = /** @type {HTMLImageElement} */ (el('img', { class: 'full' + (f.thumbnailUrl ? ' loading' : ''), alt: f.original, decoding: 'async' }));
        if (f.thumbnailUrl) img.src = f.thumbnailUrl;
        const spin = el('div', { class: 'spin' }, el('div', { class: 'spinner', role: 'status', 'aria-label': 'Loading preview' }));
        if (f.thumbnailUrl) ui.stage.prepend(img, spin); else ui.stage.prepend(spin);
        img.addEventListener('click', () => ui.stage.classList.toggle('actual'));
        const full = new Image();
        full.decoding = 'async';
        full.addEventListener('load', () => {
          if (!live()) return;
          img.src = full.src;
          img.classList.remove('loading');
          if (!img.isConnected) ui.stage.prepend(img);
          spin.remove();
          setDims(full.naturalWidth, full.naturalHeight);
        });
        full.addEventListener('error', () => {
          if (!live()) return;
          spin.remove();
          img.classList.remove('loading');
          if (f.thumbnailUrl) note('Showing the thumbnail: the original could not be shown');
          else ui.stage.prepend(noPreview(f, 'The original could not be shown'));
        });
        full.src = f.url;
        break;
      }
      case 'video': {
        const v = /** @type {HTMLVideoElement} */ (el('video', { controls: true, preload: 'metadata', playsinline: true, poster: f.thumbnailUrl || null, src: f.url }));
        v.addEventListener('loadedmetadata', () => { if (live()) setDims(v.videoWidth, v.videoHeight, v.duration); });
        v.addEventListener('error', () => { if (live()) { v.remove(); ui.stage.prepend(noPreview(f, 'This browser cannot play this video')); } });
        ui.stage.prepend(v);
        break;
      }
      case 'audio': {
        const a = /** @type {HTMLAudioElement} */ (el('audio', { controls: true, preload: 'metadata', src: f.url }));
        a.addEventListener('loadedmetadata', () => { if (live()) setDuration(a.duration); });
        ui.stage.prepend(el('div', { class: 'nopreview' }, icon('audio'), el('strong', { text: f.original }), a));
        break;
      }
      default:
        ui.stage.prepend(noPreview(f));
    }
  }

  // --- navigation ------------------------------------------------------------------
  /** @param {number} i @param {HTMLElement | null} [from] */
  function open(i, from) {
    index = i; file = o.items()[i]; opener = from || null;
    fillInfo();
    loadStage();
    if (!ui.dialog.open) ui.dialog.showModal();
    ui.close.focus();
    setHash(current().name);
  }
  /** @param {number} step */
  function go(step) {
    const items = o.items();
    const n = index + step;
    if (n < 0 || n >= items.length) return;
    index = n; file = items[n];
    fillInfo();
    loadStage();
    setHash(current().name);
    ui.live.textContent = 'File ' + (index + 1) + ' of ' + items.length + ': ' + current().original;
  }

  ui.dialog.addEventListener('close', () => {
    clearStage(); // stops video/audio
    setHash(null);
    const target = opener && opener.isConnected ? opener : file && o.tileButton(file.name);
    if (target) target.focus();
  });
  ui.dialog.addEventListener('click', (e) => { if (e.target === ui.dialog) ui.dialog.close(); });
  ui.dialog.addEventListener('keydown', (e) => {
    if (e.target instanceof Element && e.target.closest('input, textarea, select, video, audio')) return;
    if (e.key === 'ArrowLeft') { e.preventDefault(); go(-1); }
    else if (e.key === 'ArrowRight') { e.preventDefault(); go(1); }
  });
  ui.close.addEventListener('click', () => ui.dialog.close());
  ui.prev.addEventListener('click', () => go(-1));
  ui.next.addEventListener('click', () => go(1));
  /** @type {number | null} */
  let swipeX = null;
  ui.stage.addEventListener('pointerdown', (e) => {
    const onControl = e.target instanceof Element && e.target.closest('video, audio, .v-nav');
    swipeX = ui.stage.classList.contains('actual') || onControl ? null : e.clientX;
  });
  ui.stage.addEventListener('pointerup', (e) => {
    if (swipeX === null) return;
    const dx = e.clientX - swipeX; swipeX = null;
    if (Math.abs(dx) > 60) go(dx < 0 ? 1 : -1);
  });

  // --- actions ---------------------------------------------------------------------
  ui.copy.addEventListener('click', () => copy(current().url, 'Link copied'));
  ui.copy2.addEventListener('click', () => copy(current().url, 'Link copied'));
  ui.link.addEventListener('focus', () => /** @type {HTMLInputElement} */ (ui.link).select());
  ui.regen.addEventListener('click', () => busy(ui.regen, async () => {
    try {
      await api('POST', 'api/files/' + encodeURIComponent(current().name) + '/thumbnail');
      toast('Thumbnail queued');
      o.refresh();
    } catch (e) { toastError(e); }
  }));
  ui.quar.addEventListener('click', () => busy(ui.quar, async () => {
    const f = current();
    try {
      const r = await api('POST', 'api/files/' + encodeURIComponent(f.name) + (f.quarantined ? '/unquarantine' : '/quarantine'));
      f.quarantined = !f.quarantined;
      fillInfo();
      toast((f.quarantined ? 'Quarantined' : 'Released') + (r && r.warning ? ': ' + r.warning : ''));
      o.refresh();
    } catch (e) { toastError(e); }
  }));
  ui.del.addEventListener('click', async () => {
    const items = o.items();
    const next = items[index + 1] || items[index - 1];
    pendingName = next ? next.name : null;
    const deleted = await o.remove([current().name]);
    if (!deleted) { pendingName = null; return; }
    if (!next) ui.dialog.close();
  });

  return {
    open,
    /** Keep the card in step with a re-rendered page (rename, quarantine, delete). */
    sync() {
      if (!ui.dialog.open || !file) return;
      const items = o.items();
      const want = pendingName || file.name;
      const i = items.findIndex((x) => x.name === want);
      if (i < 0) { pendingName = null; ui.dialog.close(); return; }
      index = i; file = items[i];
      fillInfo();
      if (pendingName) { pendingName = null; loadStage(); setHash(file.name); }
    },
    /** Open the file named in #file=…, if it is on this page. */
    openFromHash() {
      const m = /^#file=(.+)$/.exec(location.hash);
      if (!m) return;
      let name;
      try { name = decodeURIComponent(m[1]); } catch (_) { return; }
      const i = o.items().findIndex((x) => x.name === name);
      if (i >= 0) open(i, o.tileButton(name)); else setHash(null);
    },
  };
}

/** Build the (empty) dialog once. @param {boolean} isAdmin */
function build(isAdmin) {
  const titleId = uid('vtitle');
  const linkId = uid('vlink');
  const detailsId = uid('h');
  const manageId = uid('h');
  /** @param {string} ic @param {string | Node} title @param {Node | string} hint @param {Record<string, any>} [attrs] */
  const manageRow = (ic, title, hint, attrs) => el('button', { class: 'mrow', type: 'button', ...attrs }, icon(ic),
    el('span', { class: 't' }, title, typeof hint === 'string' ? el('small', { text: hint }) : hint));

  const ui = {
    titleId,
    close: el('button', { class: 'btn quiet icon', type: 'button', 'aria-label': 'Close' }, icon('x')),
    headTitle: el('span', { class: 'title', 'aria-hidden': 'true' }),
    pos: el('span', { class: 'pos' }),
    prev: el('button', { class: 'v-nav prev', type: 'button', 'aria-label': 'Previous file' }, icon('chevL')),
    next: el('button', { class: 'v-nav next', type: 'button', 'aria-label': 'Next file' }, icon('chevR')),
    stage: el('div', { class: 'v-stage' }),
    nameRow: el('div', { class: 'v-name' }),
    summary: el('p', { class: 'v-summary' }),
    badges: el('div', { class: 'v-badges' }),
    copy: el('button', { class: 'qa primary', type: 'button' }, icon('copy'), el('span', { text: 'Copy link' })),
    open: el('a', { class: 'qa', target: '_blank', rel: 'noopener' }, icon('external'), el('span', { text: 'Open' })),
    download: el('a', { class: 'qa' }, icon('download'), el('span', { text: 'Download' })),
    link: el('input', { id: linkId, type: 'text', readonly: true }),
    copy2: el('button', { class: 'mini', type: 'button', 'aria-label': 'Copy link' }, icon('copy')),
    details: el('dl', { class: 'rows' }),
    regen: manageRow('refresh', 'Regenerate thumbnail', 'Rebuild the preview image'),
    quarTitle: el('span', { text: 'Quarantine' }),
    quarHint: el('small'),
    quar: el('span'),
    del: manageRow('trash', 'Delete file', 'Removes it from storage for good', { class: 'mrow danger' }),
    live: el('div', { class: 'sr-only', 'aria-live': 'polite' }),
    dialog: /** @type {HTMLDialogElement} */ (el('dialog')),
  };
  ui.quar = manageRow('shield', ui.quarTitle, ui.quarHint, { hidden: !isAdmin });
  ui.stage.append(ui.prev, ui.next);
  ui.dialog = /** @type {HTMLDialogElement} */ (el('dialog', { class: 'viewer', 'aria-labelledby': titleId },
    el('div', { class: 'v-head' }, ui.close, ui.headTitle, ui.pos),
    el('div', { class: 'v-body' },
      ui.stage,
      el('aside', { class: 'v-info', 'aria-label': 'File details' },
        el('div', { class: 'v-scroll' },
          el('header', { class: 'v-title' }, ui.nameRow, ui.summary, ui.badges),
          el('div', { class: 'v-quick', role: 'group', 'aria-label': 'Quick actions' }, ui.copy, ui.open, ui.download),
          el('div', { class: 'v-link' }, el('label', { class: 'sr-only', for: linkId, text: 'Public link' }), ui.link, ui.copy2),
          el('section', { 'aria-labelledby': detailsId }, el('h3', { id: detailsId, text: 'Details' }), ui.details),
          el('section', { 'aria-labelledby': manageId }, el('h3', { id: manageId, text: 'Manage' }),
            el('div', { class: 'rows' }, ui.regen, ui.quar, ui.del))))),
    ui.live));
  return ui;
}
