// SPDX-License-Identifier: MIT
// @ts-check
// Multi-select: the selected set (kept across pages), the floating selection bar, and
// tap / long-press handling on the grid. While anything is selected, a tap toggles
// selection instead of opening the file, like a phone gallery.

import { plural } from '../../core/format.js';

/**
 * @param {{ grid: HTMLElement, bar: HTMLElement, count: HTMLElement, selectPage: HTMLElement,
 *           names: () => string[] }} o   names(): files on the current page, in grid order
 */
export function createSelection(o) {
  /** @type {Set<string>} */
  const selected = new Set();

  function update() {
    const n = selected.size;
    o.bar.hidden = n === 0;
    o.count.textContent = plural(n, 'file') + ' selected';
    o.grid.classList.toggle('selecting', n > 0);
    const onPage = o.names();
    o.selectPage.setAttribute('aria-pressed', String(onPage.length > 0 && onPage.every((x) => selected.has(x))));
  }

  /** @param {string} name @param {boolean} on */
  function set(name, on) {
    if (on) selected.add(name); else selected.delete(name);
    const li = o.grid.children[o.names().indexOf(name)];
    if (li) {
      li.classList.toggle('selected', on);
      const cb = /** @type {HTMLInputElement | null} */ (li.querySelector('.pick input'));
      if (cb) cb.checked = on;
    }
    update();
  }

  o.selectPage.addEventListener('click', () => {
    const names = o.names();
    const on = !names.every((x) => selected.has(x));
    names.forEach((x) => set(x, on));
  });

  return {
    has: (/** @type {string} */ name) => selected.has(name),
    get size() { return selected.size; },
    names: () => Array.from(selected),
    set,
    toggle: (/** @type {string} */ name) => set(name, !selected.has(name)),
    clear: () => Array.from(selected).forEach((x) => set(x, false)),
    /** Drop names (after a delete) without touching tiles. @param {string[]} names */
    forget(names) { names.forEach((x) => selected.delete(x)); update(); },
    update,
  };
}

/**
 * Tap and long-press on tiles. Long-press is cancelled by a scroll-sized move.
 * @param {HTMLElement} grid
 * @param {{ onTap: (index: number, button: HTMLElement) => void, onLongPress: (index: number) => void }} o
 */
export function bindTileGestures(grid, o) {
  /** @type {{ x: number, y: number, t: ReturnType<typeof setTimeout> } | null} */
  let press = null;
  let longPressed = false;
  /** @param {Element} btn */
  const indexOf = (btn) => Number(/** @type {HTMLElement} */ (btn.closest('.tile')).dataset.i);
  const cancel = () => { if (press) { clearTimeout(press.t); press = null; } };

  grid.addEventListener('pointerdown', (e) => {
    const b = e.target instanceof Element && e.target.closest('.tile-open');
    if (!b || e.button !== 0) return;
    longPressed = false;
    press = { x: e.clientX, y: e.clientY, t: setTimeout(() => {
      longPressed = true;
      o.onLongPress(indexOf(b));
      if (navigator.vibrate) navigator.vibrate(10);
    }, 500) };
  });
  grid.addEventListener('pointermove', (e) => {
    if (press && Math.hypot(e.clientX - press.x, e.clientY - press.y) > 10) cancel();
  });
  ['pointerup', 'pointerleave', 'pointercancel'].forEach((ev) => grid.addEventListener(ev, cancel));
  grid.addEventListener('contextmenu', (e) => {
    if (e.target instanceof Element && e.target.closest('.tile-open') && matchMedia('(pointer: coarse)').matches) e.preventDefault();
  });
  grid.addEventListener('click', (e) => {
    const b = e.target instanceof Element && e.target.closest('.tile-open');
    if (!b) return;
    if (longPressed) { longPressed = false; return; }
    o.onTap(indexOf(b), /** @type {HTMLElement} */ (b));
  });
}
