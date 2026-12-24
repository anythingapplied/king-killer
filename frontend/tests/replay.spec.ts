// Replays: a finished solo game can be watched move by move from the
// game-over card. The game is played out quickly by a second socket in the
// same browser (same profile cookie, so it holds the seat): it plays its
// first card each turn and discards everything when hit, until the table
// loses. The replay's correctness is covered by the server tests (replay.rs);
// this checks the page end to end. The fixture boots a fresh API.
//
// Changes:
// - 2026-12-23: The game-over card's review, and its Watch button.
// - 2026-12-07: Created.
import { test, expect, DEV_URL } from './fixtures';

test('a finished game can be replayed from the game-over card', async ({ page }) => {
    test.setTimeout(90_000);
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto(DEV_URL);
    await page.click('button:has-text("1 Player")');
    await page.waitForSelector('[data-testid="hand-area"] img');
    await expect(page).toHaveURL(/game=/);
    const id = new URL(page.url()).searchParams.get('game')!;

    const outcome = await page.evaluate(async (room: string) => new Promise<string>((resolve, reject) => {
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
    expect(outcome).not.toBe('"InProgress"');

    // The review arrives by itself. A player this careless always has a worst
    // move; Watch opens the replay on it, with the verdict beside the board.
    const worst = page.getByTestId('review-worst');
    await expect(worst).toBeVisible({ timeout: 45_000 });
    await expect(worst).toContainText(/\d+% to win/);
    await page.getByTestId('review-worst-watch').click();
    const replay = page.getByTestId('replay');
    await expect(page.getByTestId('replay-step')).toHaveText(/^Move \d+ of \d+$/);
    await expect(replay.getByTestId('review-worst')).toBeVisible();
    await replay.getByRole('button', { name: 'Close' }).click();
    await expect(replay).toHaveCount(0);

    await page.getByTestId('replay-open').click();
    await expect(page.getByTestId('replay-step')).toHaveText('The deal');
    await expect(page.getByTestId('replay-hands')).toBeVisible();
    await expect(replay.getByTestId('review-worst')).toBeVisible();
    await page.getByTestId('replay-next').click();
    await expect(page.getByTestId('replay-step')).toHaveText(/^Move 1 of \d+$/);
    await expect(page.getByTestId('replay-events')).toContainText('played');
    await page.keyboard.press('ArrowLeft');
    await expect(page.getByTestId('replay-step')).toHaveText('The deal');
    await page.getByTestId('replay-last').click();
    await expect(page.getByTestId('replay-result')).toContainText(outcome.includes('Lost') ? 'Defeated' : 'Victory');
    await replay.getByRole('button', { name: 'Close' }).click();
    await expect(replay).toHaveCount(0);

    // The same game from My stats.
    await page.goto(DEV_URL);
    await page.getByTestId('my-stats-open').click();
    await page.getByTestId('my-stats-replay').first().click();
    await expect(page.getByTestId('replay-step')).toHaveText('The deal');
});
