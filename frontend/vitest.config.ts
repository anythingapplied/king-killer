/**
 * vitest.config.ts - Vitest settings for the unit tests in unit/.
 *
 * Changes:
 * - 2026-09-10: Created.
 * - 2026-12-08: Header added.
 */
import { defineConfig } from 'vitest/config';

export default defineConfig({
    test: {
        include: ['unit/**/*.test.ts'],
        environment: 'node',
    },
});