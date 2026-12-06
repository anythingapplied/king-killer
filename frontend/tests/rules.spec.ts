// "How to play" opens from the main menu and from a game's "?" button.
// The fixture boots a fresh API for each test; see tests/fixtures.ts.
//
// Changes:
// - 2026-12-05: Created.
import { test, expect, DEV_URL } from './fixtures';

test('how to play opens from the menu and from a game', async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto(DEV_URL);
    await page.getByTestId('rules-open').click();
    const rules = page.getByTestId('rules');
    await expect(rules).toBeVisible();
    await expect(rules).toContainText('Jack: 20 health, attacks for 10');
    await rules.getByRole('button', { name: 'Close' }).click();
    await expect(rules).toHaveCount(0);

    await page.click('button:has-text("1 Player")');
    await page.waitForSelector('[data-testid="hand-area"] img');
    await page.getByTestId('rules-toggle').click();
    await expect(rules).toBeVisible();
    // The body scrolls inside the dialog on a phone, so the last section is reachable.
    await rules.getByText('Playing together').scrollIntoViewIfNeeded();
    await expect(rules.getByText('Playing together')).toBeInViewport();
    await rules.getByRole('button', { name: 'Close' }).click();
    await expect(rules).toHaveCount(0);
});
