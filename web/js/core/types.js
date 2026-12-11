// SPDX-License-Identifier: MIT
// @ts-check
// Shared JSDoc shapes for API data. Types only: import them in JSDoc with
// `import('../core/types.js').FileItem`; nothing here runs.

/** @typedef {{ used: number, limit: number | null }} Quota */

/**
 * @typedef {object} User
 * @property {number} id
 * @property {string} username
 * @property {boolean} is_admin
 * @property {boolean} must_change_password
 */

/**
 * @typedef {object} Me
 * @property {User} user
 * @property {string} csrf
 * @property {Quota} quota
 * @property {string} [uploadMode]
 * @property {boolean} [directReady]
 * @property {boolean} [stripMetadata]
 * @property {boolean} [hasPassword]
 */

/**
 * @typedef {object} FileItem
 * @property {string} name        public (generated) name
 * @property {string} url         public URL
 * @property {string | null} thumbnailUrl
 * @property {string} original    private display name
 * @property {string} type        content type
 * @property {number} size
 * @property {number} created_at  unix seconds
 * @property {string} username
 * @property {boolean} quarantined
 * @property {string} status      'ok' | 'missing'
 * @property {string} source      'upload' | 'v6' | 'adopted'
 */

/**
 * @typedef {object} LinkItem
 * @property {string} slug
 * @property {string} url
 * @property {string} shortUrl
 * @property {number} hits
 * @property {string} username
 */

/**
 * @template T
 * @typedef {{ items: T[], page: number, per_page: number, total: number }} PageOf
 */

export {};
