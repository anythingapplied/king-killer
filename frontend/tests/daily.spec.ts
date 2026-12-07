// The daily challenge: today's solo deal from the menu, scored on its first
// finish only, with the deal's replay held back until tomorrow. Scoring and
// ranking rules are covered by the server tests (daily.rs); the fixture
// boots a fresh API.
//
// Changes:
// - 2026-12-07: Created.
import type { Page } from '@playwright/test';
import { test, expect, DEV_URL } from './fixtures';

// Plays the open solo room to the end over a second socket (same cookie,
// so it holds the seat), as tests/replay.spec.ts does. Returns the status.
const finishSolo = async (page: Page, id: string): Promise<string> => {
    return page.evaluate(async (room: string) => new Promise<string>((resolve, reject) => {
        const ws = new WebSocket(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/api/ws/${room}`);
        const give = window.setTimeout(() => reject(new Error('the game did not finish')), 60_000);
        ws.onmessage = (event) => {
            const msg = JSON.parse(event.data);
            if (msg.type !== 'State') return;
            const game = msg.payload.game;
            if (game.status !== 'InProgress') { window.clearTimeout(give); ws.close(); resolve(JSON.stringify(game.status)); return; }
            const hand = game.players[msg.payload.you].hand.length;
            if (typeof game.phase === 'object' && 'AwaitingDiscard' in game.phase) {
                ws.send(JSON.stringify({ type: 'DiscardCards', payload: { indices: [...Array(hand).keys()] } }));
            } else if (hand === 0) {
                ws.send(JSON.stringify({ type: 'UseSoloJester' }));
            } else {
                ws.send(JSON.stringify({ type: 'PlayCards', payload: { indices: [0] } }));
            }
        };
        ws.onerror = () => reject(new Error('socket error'));
    }), id);
};

const startDailySolo = async (page: Page): Promise<string> => {
    await page.goto(DEV_URL);
    await page.getByTestId('daily-open').click();
    await page.getByTestId('daily-play').click();
    await page.waitForSelector('[data-testid="hand-area"] img');
    await expect(page.getByTestId('daily-badge')).toBeVisible();
    return new URL(page.url()).searchParams.get('game')!;
};

test("today's challenge is scored once and keeps its replay for tomorrow", async ({ page }) => {
    test.setTimeout(120_000);
    await page.setViewportSize({ width: 390, height: 844 });

    const first = await startDailySolo(page);
    const result = await finishSolo(page, first);
    expect(result).not.toBe('"InProgress"');
    await expect(page.getByTestId('daily-board-open')).toBeVisible();
    await expect(page.getByTestId('replay-open'), "today's deal has no replay yet").toHaveCount(0);

    await page.getByTestId('daily-board-open').click();
    await expect(page.getByTestId('daily-mine')).toContainText(/You (won|lost) in \d+ turns? today/);
    await expect(page.getByTestId('daily-board').locator('li')).toHaveCount(1);
    await expect(page.getByTestId('daily-streak')).toContainText('1 day');

    // The same deal again from the menu: plays, but isn't scored a second time.
    await page.goto(DEV_URL);
    await page.getByTestId('daily-open').click();
    await expect(page.getByTestId('daily-play'), 'already played this size today').toHaveCount(0);
    await page.getByRole('tab', { name: '2 players' }).click();
    await expect(page.getByTestId('daily-play')).toHaveText('Start a 2-player table');
});
