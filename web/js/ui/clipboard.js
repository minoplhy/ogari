// SPDX-License-Identifier: MIT
// @ts-check
// Copy to the clipboard, with a selectable dialog as the fallback (insecure origins,
// blocked permissions).

import { toast } from './toast.js';
import { promptDialog } from './dialog.js';

/** @param {string} text @param {string} [okMessage] */
export async function copy(text, okMessage) {
  try {
    await navigator.clipboard.writeText(text);
    toast(okMessage || 'Copied');
  } catch (_) {
    await promptDialog({ title: 'Copy', label: 'Select the text and copy it', value: text, readonly: true });
  }
}
