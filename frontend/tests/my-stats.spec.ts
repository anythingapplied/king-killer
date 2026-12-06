// My stats opens from the main menu. A fresh server has no results, so it
// shows the empty state, before and after this browser gets a profile;
// the record itself is covered by the server tests (profiles.rs).
// The fixture boots a fresh API for each test; see tests/fixtures.ts.
//
// Changes:
// - 2026-12-05: Created.
import { test, expect, DEV_URL } from './fixtures';

test('my stats opens from the menu and explains an empty record', async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto(DEV_URL);
    await page.getByTestId('my-stats-open').click();
    const stats = page.getByTestId('my-stats');
    await expect(page.getByTestId('my-stats-empty')).toBeVisible();
    await stats.getByRole('button', { name: 'Close' }).click();
    await expect(stats).toHaveCount(0);

    // A game gives this browser a profile; still nothing finished.
    await page.click('button:has-text("1 Player")');
    await page.waitForSelector('[data-testid="hand-area"] img');
    await page.goto(DEV_URL);
    await page.getByTestId('my-stats-open').click();
    await expect(page.getByTestId('my-stats-empty')).toBeVisible();
});
