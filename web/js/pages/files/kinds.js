// SPDX-License-Identifier: MIT
// @ts-check
// File kinds (image, video, …) from the content type, and the tile shown for files
// without a thumbnail.

import { el } from '../../core/dom.js';
import { icon } from '../../core/icons.js';

/** @typedef {'image' | 'video' | 'audio' | 'doc' | 'zip' | 'other'} Kind */

/** @type {Record<Kind, string>} */
export const KIND_ICON = { image: 'image', video: 'video', audio: 'audio', doc: 'doc', zip: 'zip', other: 'file' };

/** @param {import('../../core/types.js').FileItem} f @returns {Kind} */
export function kindOf(f) {
  const t = (f.type || '').toLowerCase();
  if (t.startsWith('image/')) return 'image';
  if (t.startsWith('video/')) return 'video';
  if (t.startsWith('audio/')) return 'audio';
  if (t === 'application/pdf' || t.startsWith('text/') || /word|document|sheet|presentation|rtf|epub/.test(t)) return 'doc';
  if (/zip|gzip|x-tar|7z|rar|bzip|xz|zstd|compressed/.test(t)) return 'zip';
  return 'other';
}

/** Thumbnails exist for images and (with ffmpeg) videos only. @param {import('../../core/types.js').FileItem} f */
export function canThumbnail(f) {
  const k = kindOf(f);
  return k === 'image' || k === 'video';
}

/** Short extension for labels, e.g. "PDF". @param {import('../../core/types.js').FileItem} f */
export function extOf(f) {
  const n = f.original || f.name;
  const i = n.lastIndexOf('.');
  return i > 0 && i < n.length - 1 ? n.slice(i + 1).slice(0, 5) : 'file';
}

/** Tinted tile with a type icon, for files without a thumbnail. @param {import('../../core/types.js').FileItem} f */
export function kindVisual(f) {
  const k = kindOf(f);
  return el('span', { class: 'kind k-' + k }, icon(KIND_ICON[k]),
    el('span', { class: 'ext', text: extOf(f) }), el('span', { class: 'fname', text: f.original }));
}
