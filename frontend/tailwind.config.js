/**
 * tailwind.config.js - Tailwind settings: which files to scan for class names.
 *
 * Changes:
 * - 2026-09-09: Created.
 * - 2026-12-08: Header added.
 */
/** @type {import('tailwindcss').Config} */
export default {
  content: [
    "./index.html",
    "./src/**/*.{js,ts,jsx,tsx}",
  ],
  theme: {
    extend: {},
  },
  plugins: [],
}
