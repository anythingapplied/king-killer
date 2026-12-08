/**
 * device-link.spec.ts - Browser tests: linking a second device with a one-time code.
 *
 * Changes:
 * - 2026-11-29: Created.
 * - 2026-12-08: Header added.
 */
// Linking another device with a one-time code: the second device becomes the
// same player, back in the same seat, with no password. The fixture boots the
// API; each browser context is a separate device.
import { test, expect, DEV_URL } from './fixtures';

test('a code from one device puts the other in the same seat', async ({ browser }) => {
    const phone = await (await browser.newContext()).newPage();
    await phone.goto(DEV_URL);
    await phone.fill('input[placeholder="YOUR NAME"]', 'Alice');
    await phone.click('button:has-text("2 Players")');
    await phone.waitForSelector('[data-testid="hand-area"] img');
    const gameUrl = phone.url();

    // The phone shows a code from the menu.
    await phone.getByRole('button', { name: 'Exit' }).click();
    await phone.getByTestId('link-device-open').click();
    await phone.getByRole('button', { name: 'Show a code' }).click();
    const code = (await phone.getByTestId('link-code').innerText()).trim();
    expect(code).toMatch(/^[A-Z2-9]{4}-[A-Z2-9]{4}$/);

    // The laptop, a fresh browser, types it in - lowercase, without the dash.
    const laptop = await (await browser.newContext()).newPage();
    await laptop.goto(DEV_URL);
    await laptop.getByTestId('link-device-open').click();
    await laptop.getByLabel('Link code').fill(code.replace('-', '').toLowerCase());
    await laptop.getByRole('button', { name: 'Link', exact: true }).click();
    await expect(laptop.getByTestId('link-done')).toContainText('Alice');
    await laptop.getByTestId('link-device').getByRole('button', { name: 'Close' }).click();
    await expect(laptop.locator('input[placeholder="YOUR NAME"]'), 'the menu takes the linked name').toHaveValue('Alice');

    // Opening the game puts the laptop straight into Alice's seat: no name
    // prompt, no second player.
    await laptop.goto(gameUrl);
    await laptop.waitForSelector('[data-testid="hand-area"] img');
    await expect(laptop.getByTestId('name-prompt')).toHaveCount(0);
    await expect(laptop.locator('button[title="Click to change your name"]')).toContainText(/ALICE/i);
    await expect(laptop.getByTestId('watching-row')).toHaveCount(0);

    // The code is used up.
    const thief = await (await browser.newContext()).newPage();
    await thief.goto(DEV_URL);
    await thief.getByTestId('link-device-open').click();
    await thief.getByLabel('Link code').fill(code);
    await thief.getByRole('button', { name: 'Link', exact: true }).click();
    await expect(thief.getByRole('alert')).toContainText("didn't work");
});

test('a device that has never played is told to play first', async ({ page }) => {
    await page.goto(DEV_URL);
    await page.getByTestId('link-device-open').click();
    await page.getByRole('button', { name: 'Show a code' }).click();
    await expect(page.getByRole('alert')).toContainText('create or join a game first');
});
