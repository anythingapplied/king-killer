/**
 * postcss.config.js - PostCSS pipeline for the web client: Tailwind, then Autoprefixer.
 *
 * Changes:
 * - 2026-09-09: Created.
 * - 2026-12-08: Header added.
 */
export default {
  plugins: {
    "@tailwindcss/postcss": {},
    autoprefixer: {},
  },
}
