# King Killer

A mobile-first web implementation of King Killer, a co-operative card game.
Rust rules engine, Rust server, React frontend, SQLite persistence.

No accounts, no lobbies: you create a room, share the link, and whoever opens it
takes a seat. Anyone arriving after the seats are full watches instead. A
browser keeps a lasting player profile (a cookie) so finished games count
toward the leaderboard.

## Layout

| Path | What it is |
|---|---|
| `king-killer-core/` | The rules engine. Pure logic, no I/O, no networking. |
| `king-killer-api/` | HTTP + WebSocket server, SQLite persistence, room membership. |
| `frontend/` | React + Vite + Tailwind client. |
| `scripts/` | Card art generation and a dev launcher. |

The rules live in Rust specifically so they can be reused from OpenSpiel for
game-theory work — that's why `king-killer-core` has no dependency on the server.

## Running it

```bash
# Backend (http://localhost:3000)
cd king-killer-api && cargo run

# Frontend (http://localhost:5173, proxies the API)
cd frontend && npm install && npm run dev
```

Open the game on :5173. Vite forwards `/api` (and the WebSocket) to :3000
(`frontend/vite.config.ts`), so the page and the API share one origin in
development as they do in production, where the API serves the built page.
The server has no CORS, and the profile cookie only works same-origin.

`scripts/dev.sh` starts both under `nix shell` and logs to `backend.log` /
`frontend.log`. The repo targets NixOS via `devenv.nix`, but nothing outside
`dev.sh` assumes Nix.

`DATA_DIR` sets where `kingkiller.db` lives (default `./data`). Migrations in
`king-killer-api/migrations/` run automatically at startup.

## Tests

```bash
cargo test                      # rules engine + server
cd frontend && npm test         # unit tests (vitest)
cd frontend && npm run lint     # eslint
cd frontend && npm run test:e2e # playwright — see below
```

The Playwright specs start everything themselves: `webServer` in
`playwright.config.ts` starts (or reuses) the Vite dev server, and the fixture in
`frontend/tests/fixtures.ts` boots a fresh API with a throwaway database for
each test. They only need the API binary built (`cargo build -p king-killer-api`)
and port 3000 free. Every test owns that port, so they run one at a time.

## Things that will bite you

**Determinism is load-bearing.** A game is reproducible from
`(seed, RULES_VERSION, ordered actions)`, which is what the `game_history` table
stores. All randomness goes through `GameRng`. **Any change to the rules or to
the RNG must bump `RULES_VERSION`** in `king-killer-core/src/lib.rs`, or stored
histories will silently replay into a different game. **If the change touches
play after the deal, also raise `PLAY_RULES_SINCE` to the new version**:
replays accept every version from it up (see below).

Replays depend on this. Each deal's starting state is stored as a `deal` row
in `game_history`, and `GET /api/game/{id}/replay/{seed}` runs the rows after
it through the server's own `apply_action` (`king-killer-api/src/replay.rs`).
A replay is served only once the game is over, and a finished room's snapshot
carries `replay_seed` for it. The live seed itself never reaches a client: it
would reveal every shuffle.

A change that alters only the deal (like version 5: a solo hand always opens
with a Diamond) leaves replays working: a replay starts from the stored deal,
so `build` accepts any version from `PLAY_RULES_SINCE` up. A daily challenge
keeps the version it was first drawn under (`daily_seeds.rules_version`) and is
dealt with `GameState::new_with_seed_under`, so a deal never changes mid-day.

**The play of the game is judged by a bot.** `GET /api/game/{id}/review/{seed}`
names a finished game's best and worst move. `king-killer-core/src/review.rs`
takes each decision, re-deals every card that player couldn't see, and lets
`bot.rs` play on from each option; the share of games won is that option's
chance. It is made in the background on the first request (`202`, then `200`),
one at a time, and kept in `game_reviews`. **A change to the rules, the bot or
the judging must bump `REVIEW_METHOD`**, or old reviews stay as they were; the
bot's settings were tuned to today's rules, and a test fails if it stops
winning. Jester moves are left out of the judging (never picked, never
suggested), as they would win most comparisons. It hides today's challenge
exactly as the replay does.

**The board can be behind the server.** After a kill the page stays on the
beaten enemy for about two seconds (`frontend/src/defeatHold.ts`), while the
server has moved on. Cards are sent by their place in the hand, so no move may
be sent in that time: a new action is blocked during the hold unless it is
added to `allowedDuringHold`.

**Undo restores a snapshot; it doesn't reverse the move.** `Room::undo` keeps
the whole `GameState` from before each move that revealed nothing (RNG
included, so a replayed Hearts heal shuffles the same way). A move that puts
hidden cards face up - a draw, a new enemy - or ends the game clears the stack,
and so does the next player acting. `GameState::is_undoable_from` is the rule.
An undo is an `undo` row in `game_history`, so a replay must keep the same
stack to know what that row restores.

**Some rules are implemented twice.** `frontend/src/gameLogic.ts` mirrors
`is_valid_combo`, `attack_value` and the clubs-doubling logic so the UI can grey
out illegal cards. The server is authoritative and **rejects invalid actions
silently**, so a divergence between the two shows up as a button that does
nothing rather than an error. Change them together.

**Rooms outlive games.** A `Room` holds its members; the `GameState` inside it
is replaced whenever a new deal starts. Anything that should survive a re-deal
(membership, chat, who the host is) belongs on `Room`, not on `GameState`.

**Seats are shuffled every deal.** Who plays is fixed (host, then whoever is
connected, then the newest arrivals), but where they sit is random, and the
starter is drawn from a bag: anyone seated who hasn't started this round,
refilled once everyone has. So never assume the host is seat 0, or that a
member keeps a seat number across deals - anything keyed by seat must be
remapped in `reassign_seats` (chat is), or keyed by member token instead.

**The whole `Room` is serialized into one `state_json` column.** New room-level
fields need `#[serde(default)]` but no migration. The flip side: a field added
*without* a default makes every stored room fail to parse, and they're skipped
at startup — loudly, but skipped.

**The server exits when idle** (two minutes, see `idle_timeout`) so it can
scale to zero. Clients reconnect transparently and replay buffered actions, so
this is invisible mid-game — but it means nothing may live only in server
memory. The client's 30-second `Ping` deliberately does *not* reset the idle
timer.

**Identity comes from the connection, never the message body.** The browser's
`HttpOnly` profile cookie rides along with the WebSocket and every request; the
server finds the member that profile holds in the room (`member_token_for`),
then looks up that member's seat *each time it needs it* (a re-deal moves
seats). The member's token stays on the server - the page never sees one. That
is what authorizes host-only actions (`NewGame`, `Reset`) and acting as yourself
(`SetName`, `SendChat`). Everything else targets the game's own
`current_player_index`. Don't add an action that trusts a seat sent in its
payload, and don't cache a connection's seat.

**Player profiles and the leaderboard.** The first create or join from a
browser sets `__Host-kk-player`, an `HttpOnly`, `Secure`, `SameSite=Lax` cookie
holding a random secret; the `players` table keeps only its SHA-256. A room maps
each member token to a profile (`Room::profiles`), the profile takes the
member's latest name, and a game that reaches Won or Lost is written once to
`game_results` / `game_result_players`. `GET /api/leaderboard` ranks players
and teams (the same people, any seats) per table size by the lower bound of
the 95% Wilson interval. A new device or cleared site data starts a new
profile - unless it is linked: "Link a device" on the menu shows a one-time
code (10 minutes, single use, only its hash stored) that, typed on the other
device, gives that browser its own cookie for the same profile
(`player_devices`). Its seats move over; results it earned under its old
profile stay with that one.
Every POST must carry `X-Requested-With: king-killer` (`frontend/src/api.ts`
adds it) so another site can't act with a visitor's cookie. See
`king-killer-api/src/profiles.rs`.

**Times are UTC.** SQLite's `CURRENT_TIMESTAMP` (stored rows) and the chat's
epoch milliseconds; the page shows chat times in the viewer's local time.

### The daily challenge

Each UTC day gets one random seed per table size (`daily_seeds`), so everyone
at that size plays the same deal. Only a player's first finish of a size
counts (`daily_result_players` is unique on day, size and player), and a table
is not recorded if anyone at it has already finished that size today. Only a
room's first deal is the challenge; dealing again starts a normal game. The
seed and the replay of today's deals stay hidden until the next day, so the
deal can't be looked up. Code: `king-killer-api/src/daily.rs`.

## Security and data

**What it holds** (Standards 4.7). Player names as typed, chat messages, the
game state, finished-game results, and push-subscription endpoints. Names and
chat can carry personal data, so treat the database as **Confidential**:
HTTPS only (`force_https` on Fly), and the volume and its backups are for the
people who run the server. Nothing else about players is collected: no
e-mail, no accounts, no addresses in the database.

**How long it's kept: 3 years after last use.** A room (with its chat,
members' names and push subscriptions) goes 3 years after its last action, an
action-history row or a game's review 3 years after it was written, a finished game 3 years after
it ended, and a player profile 3 years after it was last used, once no kept
result needs it. The server sweeps at startup and daily
(`king-killer-api/src/retention.rs`), so the leaderboard covers the last three
years. Decided by Luke Alfuth, 2026-11-27.

**If something goes wrong** (4.15). Tell **Dan** (the repository owner,
anythingjewish@gmail.com) straight away about a suspected leak, a breach or
exposed data - before investigating. Contain it (rotate the secret, take the
app down if needed) but keep the logs and data that show what happened.

**Threat model** (4.1, STRIDE), and how each is handled:

| Threat | Handled by |
|---|---|
| Acting as another player (spoofing) | The seat comes from the browser's `HttpOnly` profile cookie, which page scripts can't read; nothing identifying is ever taken from a message body. |
| Another site acting with a player's cookie (CSRF) | Every POST needs `X-Requested-With`; there is no CORS, so no other origin can add it. |
| Seeing hidden cards (information disclosure) | Each connection gets a view redacted for its own seat: other hands, the Tavern order, the castle order and the discard pile are hidden, and so are the deal's seed and RNG state, which would reproduce every shuffle (`seed` becomes a one-way fingerprint). |
| Script injection (tampering) | React escapes everything shown; the Content-Security-Policy allows only this origin's scripts and nothing inline. |
| Flooding rooms or seats (denial of service) | Per-client rate limits on create and join; 16 KiB WebSocket messages; capped chat and logs. |
| Reading the database (disclosure) | Profile cookies are stored only as SHA-256 hashes; seat tokens never leave the server at all. |

Not covered: there is no sign-in - an approved deviation, below.

### Approved deviations

| Rule | What is done instead | Why | Approved |
|---|---|---|---|
| 4.2 - every endpoint behind sign-in through an identity provider | Anonymous play: no sign-in. The browser's `HttpOnly` profile cookie identifies the person, and through it their seat in each room. | The game is a casual, link-shared table with no accounts by design (`AGENT.md`); nothing it holds needs more than that. Any sign-in added later must stay optional and light. | Luke Alfuth, 2026-11-27 |

## Deploying

Fly.io, via the `Dockerfile`:

```bash
fly deploy --build-arg GIT_COMMIT=$(git rev-parse HEAD)
```

`GET /api/health` then reports that commit; check it after a deploy. Fly
also polls it while the machine runs (`fly.toml`), without keeping it awake.

Pushes to main deploy themselves once the checks pass
(`.github/workflows/deploy.yml`), given a `FLY_API_TOKEN` repository secret
(`fly tokens create deploy -a king-killer`). Take a volume snapshot before a
release that migrates data. `fly.toml` sets
`auto_stop_machines` with `min_machines_running = 0`, which is the other half of
the idle-shutdown behaviour above. The database lives on a mounted volume at
`/data`.

**Rolling back.** An older image can be deployed over a newer one: the server
ignores migrations in the database that it doesn't know, which is safe because
migrations only ever add (CLAUDE.md). The older build doesn't use the newer
tables or columns, and replays of games recorded under newer rules answer
"played under older rules" until the newer image is back.

### Past games on the leaderboard (one-off)

Games that finished before the leaderboard existed can be credited with
`king-killer-api backfill-results` (a dry run that prints what it would do),
then again with `--apply`. Safe to run twice. `--alias "OLD=NEW"` (repeatable)
credits a seat named OLD to the person named NEW. Who gets credit, and what is
skipped, is in `king-killer-api/src/backfill.rs`. On Fly:

```bash
fly ssh console -a king-killer -C "/app/king-killer-api backfill-results"
```

### Removing a room (one-off)

`king-killer-api delete-room <ID>` prints what it would remove; add `--apply`
to remove the room, its history and any profile only it used. Then restart the
machine (`fly machine restart`) so the server drops its copy. See
`king-killer-api/src/admin.rs`.

### Turn alerts by Web Push (optional)

Players who turn on "Notify me on my turn" get a push when the turn reaches
them while their page isn't running - which is how turn alerts reach an iPhone
(the game must be added to the Home Screen there). Push is off until the server
has a VAPID key:

```bash
node scripts/generate_vapid_keys.js
fly secrets set VAPID_PRIVATE_KEY=<printed key> VAPID_SUBJECT=mailto:<your address>
```

The private key is a secret - set it with `fly secrets`, never commit it.
`VAPID_SUBJECT` is a contact the push services can reach you at. Without the
secrets the server logs that push is off and everything else works, including
the page-only notification. Replacing the key later invalidates existing
subscriptions; players re-subscribe by toggling notifications again.
