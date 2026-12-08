/**
 * no-token.spec.ts - Browser tests: no seat token in the page; the cookie keeps the seat across reloads.
 *
 * Changes:
 * - 2026-11-29: Created.
 * - 2026-12-08: Header added.
 */
// The page keeps no seat token (Standards 4.2): the browser's HttpOnly profile
// cookie is what holds a seat. Nothing secret in storage, and a reload still
// lands each player back in their own seat. The fixture boots the API.
import { type Page } from '@playwright/test';
import { test, expect, DEV_URL } from './fixtures';
import { joinByLink } from './helpers';

const storedKeys = (page: Page) => page.evaluate(() => Object.keys(localStorage));
const mySeatName = (page: Page) => page.locator('button[title="Click to change your name"]').innerText();

test('no token is stored, and a reload keeps each player in their seat', async ({ browser }) => {
    const host = await (await browser.newContext()).newPage();
    await host.goto(DEV_URL);
    await host.fill('input[placeholder="YOUR NAME"]', 'Hana');
    await host.click('button:has-text("2 Players")');
    await host.waitForSelector('[data-testid="hand-area"] img');

    const guest = await (await browser.newContext()).newPage();
    await joinByLink(guest, host.url(), 'Gus');
    await guest.waitForSelector('[data-testid="hand-area"] img');

    for (const page of [host, guest]) {
        const keys = await storedKeys(page);
        expect(keys.filter((k) => /token|seat_/i.test(k)), `stored: ${keys.join(', ')}`).toEqual([]);
        expect(await page.evaluate(() => document.cookie), 'and the cookie is out of reach').not.toContain('kk-player');
    }

    await host.reload();
    await guest.reload();
    await expect(host.getByTestId('name-prompt')).toHaveCount(0);
    await expect(guest.getByTestId('name-prompt')).toHaveCount(0);
    await host.waitForSelector('[data-testid="hand-area"] img');
    await guest.waitForSelector('[data-testid="hand-area"] img');
    expect(await mySeatName(host)).toMatch(/HANA/i);
    expect(await mySeatName(guest)).toMatch(/GUS/i);
    // Still two players: coming back didn't take a second seat.
    await expect(host.locator('[data-testid="hud"]')).toContainText(/GUS/i);
    await expect(host.getByTestId('watching-row')).toHaveCount(0);
});
