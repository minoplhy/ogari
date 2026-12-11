// SPDX-License-Identifier: MIT
// @ts-check
// Navigation: the top bar from the template (desktop) plus a bottom tab bar and a
// "More" sheet built here (phones; CSS decides which is visible).

import { api } from '../core/api.js';
import { el, uid } from '../core/dom.js';
import { icon } from '../core/icons.js';

export async function logout() {
  try { await api('POST', 'api/auth/logout'); } catch (_) { /* logged out anyway */ }
  location.href = 'login';
}

/**
 * "Skip to content": a plain #main link would resolve against <base href> and leave
 * the page, so focus moves in script instead.
 */
export function installSkipLink() {
  document.addEventListener('click', (e) => {
    const a = e.target instanceof Element && e.target.closest('a.skip');
    const main = document.getElementById('main');
    if (!a || !main) return;
    e.preventDefault();
    main.focus();
    main.scrollIntoView({ block: 'start' });
  });
}

/** @param {string} name */
function avatar(name) {
  return el('span', { class: 'avatar', 'aria-hidden': 'true', text: name.slice(0, 1) });
}

/**
 * @param {import('../core/types.js').Me} me
 * @param {string} page  body[data-page]
 */
export function setupNav(me, page) {
  const isAdmin = me.user.is_admin;
  const name = me.user.username;
  document.querySelectorAll('.top nav a').forEach((a) => {
    if (a.getAttribute('href') === page) a.setAttribute('aria-current', 'page');
  });
  if (isAdmin) document.querySelectorAll('.admin-only').forEach((x) => { /** @type {HTMLElement} */ (x).hidden = false; });
  const who = document.getElementById('who');
  if (who) who.replaceChildren(avatar(name), el('span', { text: name }));
  const lo = document.getElementById('logout');
  if (lo) lo.addEventListener('click', logout);
  if (document.querySelector('.top')) buildTabBar(name, isAdmin, page);
}

/** @param {string} name @param {boolean} isAdmin @param {string} page */
function buildTabBar(name, isAdmin, page) {
  /** @param {string} href @param {string} label @param {string} ic */
  const tab = (href, label, ic) => el('a', { href, 'aria-current': href === page ? 'page' : null },
    el('span', { class: 'pill' }, icon(ic)), label);
  const sheetId = uid('more');
  const moreBtn = el('button', {
    type: 'button', 'aria-expanded': 'false', 'aria-controls': sheetId, 'aria-haspopup': 'dialog',
    class: page === 'users' || page === 'storage' ? 'active' : null,
  }, el('span', { class: 'pill' }, icon('more')), 'More');
  const bar = el('nav', { class: 'tabbar', 'aria-label': 'Main' },
    tab('files', 'Files', 'grid'), tab('links', 'Links', 'link'), tab('account', 'Account', 'user'), moreBtn);

  /** @param {string} href @param {string} label @param {string} ic */
  const sheetLink = (href, label, ic) => el('a', { href, 'aria-current': href === page ? 'page' : null }, icon(ic), label);
  const scrim = el('div', { class: 'sheet-scrim', hidden: true });
  const sheet = el('div', { class: 'sheet', id: sheetId, role: 'dialog', 'aria-modal': 'true', 'aria-label': 'More', hidden: true },
    el('div', { class: 'grab' }),
    el('div', { class: 'me' }, avatar(name),
      el('div', {}, el('strong', { text: name }), el('div', { class: 'muted small', text: isAdmin ? 'Administrator' : 'User' }))),
    isAdmin ? sheetLink('users', 'Users', 'users') : null,
    isAdmin ? sheetLink('storage', 'Storage health', 'db') : null,
    el('button', { type: 'button', class: 'danger', onclick: logout }, icon('logout'), 'Log out'));

  const focusables = () => /** @type {HTMLElement[]} */ (Array.from(sheet.querySelectorAll('a, button')));
  /** @param {boolean} open */
  function setOpen(open) {
    sheet.hidden = !open;
    scrim.hidden = !open;
    moreBtn.setAttribute('aria-expanded', String(open));
    if (open) focusables()[0].focus(); else moreBtn.focus();
  }
  moreBtn.addEventListener('click', () => setOpen(sheet.hidden));
  scrim.addEventListener('click', () => setOpen(false));
  sheet.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') { e.preventDefault(); setOpen(false); return; }
    if (e.key !== 'Tab') return; // keep focus inside the sheet
    const f = focusables();
    if (e.shiftKey && document.activeElement === f[0]) { e.preventDefault(); f[f.length - 1].focus(); }
    else if (!e.shiftKey && document.activeElement === f[f.length - 1]) { e.preventDefault(); f[0].focus(); }
  });

  let dock = document.querySelector('.dock');
  if (!dock) { dock = el('div', { class: 'dock' }); document.body.append(dock); }
  dock.append(bar);
  document.body.append(scrim, sheet);
  document.body.classList.add('has-tabbar');
}
