# Daily challenge lab

Run `cargo run --release -p king-killer-core --example daily_lab -- precision 18` and select numbered plays or discards. Enter quits. Append `solve` to mark all guaranteed choices with stars and follow one solution. Omit the rule and seed to benchmark seeds 0 through 299 across all five modes. Any seed is playable, including unwinnable ones.

| Mode | Rule | Try |
| --- | --- | --- |
| standard | Normal combat | 34 |
| carry | Keep your shield when a King falls, including the killing blow | 24 |
| exact | Kill both Kings exactly | 201 |
| alternate | Against each King, consecutive attacks cannot share a suit | 207 |
| precision | Keep your shield and kill both Kings exactly | 18 |

These are synthetic solo encounters. K♥ starts at 10–30 health, followed by K♦ at 40. No Jokers. Six random non-Diamonds plus 2♦ form the hand. The three remaining Tavern cards are shown unordered. Only 2♦ can draw. K♥ blocks recycling, then K♦ blocks all further draws. A combo with 2♦ draws all three cards. Played alone it draws two, and the Tavern gives you a losing pair if one exists. Otherwise it chooses the first pair in seeded order. It does not rank winning continuations by difficulty.

The solver tries all legal attacks and discards, with a win required for every possible draw after the chosen move. Future decisions can change after seeing the draw. This proof depends on the restricted encounter design. The solver does not support arbitrary saved games.

The greedy baseline maximizes immediate damage capped at remaining HP, prefers less overkill, and discards the smallest sufficient total. Ties follow hand subset order. Unique counts deals with one guaranteed opening. Deeper requires that opening to differ from greedy and that greedy continuation still fails on at least one branch. Unusual further excludes opening with a Diamond or the highest standalone Spade. Draw traps are solvable deals where opening with 2♦ alone wins with optimal continuation for some pairs and loses for others. Example lists are capped at ten for deeper and six for draw traps. These filters measure strategy failures, not human difficulty.

## Browser play

Run `npm run lab` from `frontend` with Cargo and the frontend dependencies installed. Open http://127.0.0.1:5188/ and select a puzzle. The lab uses a local Vite middleware and the example binary. No API server or database is needed. Undo can rewind draws. Refreshing resets the puzzle.
