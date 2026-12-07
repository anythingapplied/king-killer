/**
 * types.ts - the shapes the server sends.
 *
 * Changes:
 * - 2026-12-07: `daily` on a room playing the day's challenge.
 * - 2026-12-07: `replay_seed` on a finished room's snapshot.
 * - 2026-12-07: `seed` is a deal fingerprint and `rng` is blank; the server
 *   no longer sends either (they would reveal every shuffle).
 */
export type Suit = 'Hearts' | 'Diamonds' | 'Clubs' | 'Spades';
export type SuitType = Suit;

export type Rank = 
    | { Number: number }
    | 'Ace'
    | 'Jack'
    | 'Queen'
    | 'King'
    | 'Joker';

export type RankType = Rank;

export interface Card {
    suit: Suit | null;
    rank: Rank;
    id: number;
}

export interface CombatEffect {
    id: number;
    suit: Suit;
    value: number | string;
    type: 'damage' | 'shield' | 'heal' | 'draw';
}

export interface Enemy {
    card: Card;
    current_health: number;
    max_health: number;
    base_attack: number;
    is_jester_active: boolean;
}

export type LogKind = 'Played' | 'Yielded' | 'Discarded' | 'Jester' | 'EnemyDefeated' | 'EnemyRevealed' | 'Undone';

/** One event in the running game log. `player` is null for table events. */
export interface LogEntry {
    player: number | null;
    kind: LogKind;
    cards: Card[];
}

/** One turn's play against the current enemy. Empty `cards` means a yield. */
export interface PlayRecord {
    player: number;
    cards: Card[];
}

export interface Player {
    id: number;
    name: string;
    hand: Card[];
}

/** A person attached to a room. Seats below the active game's player count
 * are that game's players; seats at or above it are spectators watching. */
export interface RoomMember {
    seat: number;
    name: string;
    /** True for whoever first joined this room. Only the host may start a new
     *  deal. Optional so a snapshot from an older server still type-checks. */
    host?: boolean;
}

/** A room chat message. `name` is the sender's name as it stood when they
 *  sent it, so a later rename doesn't rewrite history. */
export interface ChatMessage {
    seat: number;
    name: string;
    text: string;
    /** Unix epoch millis. */
    at: number;
}

/** The state broadcast by the server: the shared game plus the full room
 * roster so spectators are visible to everyone. */
export interface RoomSnapshot {
    id: string;
    game: GameState;
    members: RoomMember[];
    /** The seat this client is connected as, decided by the server from the
     *  seat token. null for a spectator or an anonymous read. Authoritative:
     *  a re-deal can move your seat, so this overrides whatever was stored at
     *  join. Optional for a snapshot from an older server. */
    you?: number | null;
    /** Optional so a snapshot from a server without chat still type-checks. */
    chat?: ChatMessage[];
    /** The seat that may take its last move back right now, if any. Sent to
     *  everyone so the table can see an undo is possible. */
    undo_seat?: number | null;
    /** The deal's seed as text, for its replay - only once the game is over. */
    replay_seed?: string | null;
    /** The UTC day, when this room is playing that day's challenge deal. */
    daily?: string | null;
}

export type TurnPhase = 
    | 'AwaitingPlay'
    | 'AwaitingNextPlayer'
    | { AwaitingDiscard: { damage_to_take: number } };

export type GameStatus = 
    | 'InProgress'
    | 'Won'
    | { Lost: string };

/** How the last defeated enemy card was resolved (serialized from the Rust enum). */
export type EnemyFate = 'Tavern' | 'Discard';

export interface GameState {
    version: number;
    /** A fingerprint of the deal, not its seed: the server never sends the
     *  seed (it would reveal every shuffle). Changes when a new deal starts. */
    seed: number;
    /** Always blank in what the server sends. */
    rng: { state: number };
    players: Player[];
    current_player_index: number;
    tavern_deck: Card[];
    castle_deck: Card[];
    discard_pile: Card[];
    played_cards: Card[];
    /** Each play against the current enemy, still grouped as it was played.
     *  Optional so a snapshot from an older server still type-checks. */
    play_log?: PlayRecord[];
    /** Whole-game history, oldest first. Optional for older snapshots. */
    game_log?: LogEntry[];
    last_played: Card[] | null;
    last_discarded: Card[] | null;
    active_enemy: Enemy | null;
    status: GameStatus;
    shield_value: number;
    phase: TurnPhase;
    solo_jesters: number;
    max_hand_size: number;
    last_enemy_fate: EnemyFate | null;
    /** Yields taken in a row since the last card was played. Optional so a
     *  snapshot written by an older server still type-checks. */
    consecutive_yields?: number;
}

export type GameAction = 
    | { type: 'PlayCards', payload: { indices: number[] } }
    | { type: 'Yield' }
    | { type: 'DiscardCards', payload: { indices: number[] } }
    | { type: 'ChooseNextPlayer', payload: { index: number } }
    | { type: 'UseSoloJester' }
    | { type: 'Reset' }
    | { type: 'NewGame', payload: { num_players: number } }
    | { type: 'SetName', payload: { seat: number, name: string } }
    // No seat: the server attributes the message to the socket's own
    // authenticated seat, so a client can't post as anyone else.
    | { type: 'SendChat', payload: { text: string } }
    // Takes back the sender's last move; the server checks it's theirs to undo.
    | { type: 'Undo' };
