import { lab, labState } from '../lab';
/**
 * useGameLogic.ts - the game screen's state: the socket, the room, the
 * local table and every action the page can send.
 *
 * Changes:
 * - 2026-12-23: No moves while the board holds a defeat, and states that
 *   arrive meanwhile no longer restart the hold (`defeatHold.ts`).
 * - 2026-12-07: `createGame(n, daily)` and `dailyDay`, for the daily challenge.
 * - 2026-12-07: `replaySeed`, the finished deal's seed for its replay.
 */
import { useState, useEffect, useRef, useMemo, useCallback } from 'react';
import type { GameState, GameAction, Card as CardType, CombatEffect, RoomSnapshot, RoomMember, ChatMessage } from '../types';
import { getAttackValue, getRankValue, isSelectionValid, calculateBlowDamage, isSuitImmune, suitOrder } from '../gameLogic';
import { decideBufferedActionsToReplay } from '../reconnectLogic';
import { installAudioUnlock, isAudioReady, isMuted, onAudioReadyChange, playBellChime, setMuted } from '../sound';
import { shouldRingTurnChime } from '../turnChime';
import {
  clearTurnNotification, disableTurnNotify, dismissHomeScreenTip, enableTurnNotify, isHomeScreenTipDismissed,
  isTurnNotifyEnabled, needsHomeScreenForAlerts, notificationPermission, shouldNotifyTurn, showTurnNotification,
  syncPushSubscription, type NotifyPermission,
} from '../turnNotify';
import { newestSeen, unreadCount } from '../chatUnread';
import { isWatching } from '../seatState';
import { undoneBy } from '../undo';
import { allowedDuringHold, boardUpdate } from '../defeatHold';
import { apiFetch, apiPostJson, readApiErrorMessage, unreachableMessage } from '../api';

const BASE_TITLE = 'King Killer';
const YOUR_TURN_TITLE = 'Your Turn! - King Killer';

// Same origin as the page by default - the API serves it in production, and
// Vite forwards /api to the API in development (vite.config.ts) - so the
// player-profile cookie rides along. REST calls go through api.ts; the
// override is for a client hosted somewhere else.
const WS_BASE = import.meta.env.VITE_WS_BASE ?? `${window.location.protocol === 'https:' ? 'wss' : 'ws'}://${window.location.host}`;

// Timings for the defeat flow (in ms). The card must be shown long enough for
// the killing blow to land - and for the cards that dealt it (the
// "Defeated by" preview) to be read - before it flies off to its pile.
const DEFEAT_BLOW_MS = 1100;
const DEFEAT_FLIGHT_MS = 650;

export interface FlightBox {
    x: number;
    y: number;
    width: number;
    height: number;
}

/**
 * A seat restored from localStorage may be garbage (hand-edited, or left over
 * from a bigger table that has since been reset), and `players[NaN]` blows up
 * the whole board. Only ever adopt a seat that parses to a real index.
 */
const parseSeat = (raw: string | null): number | null => {
  if (raw === null) return null;
  const seat = Number.parseInt(raw, 10);
  return Number.isInteger(seat) && seat >= 0 ? seat : null;
};

/**
 * A seat token an older version of this page saved for room `id`, if any.
 * The page no longer stores one - the profile cookie identifies the browser -
 * but a player mid-game when that changed still has theirs; it is sent once,
 * so the server can link it to the cookie, then forgotten.
 */
const readLegacyToken = (id: string): string | null => {
  try {
    return localStorage.getItem(`token_${id}`);
  } catch {
    return null; // storage blocked: nothing saved either
  }
};

/** Drops an older page's saved token and seat once the cookie holds the seat. */
const forgetLegacyToken = (id: string) => {
  try {
    localStorage.removeItem(`token_${id}`);
    localStorage.removeItem(`seat_${id}`);
  } catch {
    // Storage blocked: nothing to remove.
  }
};

export interface DefeatFlight {
    id: number; // uniquely identifies this defeat
    card: CardType;
    dest: 'tavern' | 'discard';
    flying: boolean; // true once the card can fly (from/to measured)
    from?: FlightBox; // screen rect of the defeated enemy
    to?: FlightBox; // screen rect the card lands on
}

/**
 * The play that just defeated the enemy, shown over it while the board holds
 * the defeat. The board lags the server during that hold, so the in-play area
 * still shows the old state - without this the winning cards were never seen.
 */
export interface KillingBlow {
    cards: CardType[];
    player: number;
}

export const useGameLogic = () => {
  const [gameId, setGameId] = useState<string | null>(null);
  const [myPlayerId, setMyPlayerId] = useState<number | null>(null);
  const [roster, setRoster] = useState<RoomMember[]>([]);
  const [localGameState, setLocalGameState] = useState<GameState | null>(null);
  const [selectedIndices, setSelectedIndices] = useState<number[]>([]);
  const [copySuccess, setCopySuccess] = useState(false);
  const [showGameOver, setShowGameOver] = useState(true);
  const [activeEffects, setActiveEffects] = useState<CombatEffect[]>([]);
  const [defeatFlight, setDefeatFlight] = useState<DefeatFlight | null>(null);
  const [killingBlow, setKillingBlow] = useState<KillingBlow | null>(null);
  // Set while the board stays on a beaten enemy (defeatHold.ts): it no longer
  // matches the server, so nothing on it may be played.
  const [boardHeld, setBoardHeld] = useState(false);
  const ws = useRef<WebSocket | null>(null);
  const gameConnectedRef = useRef(false);
  const intentionalCloseRef = useRef(false);
  const reconnectingRef = useRef(false);
  const reconnectTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const bufferedActionsRef = useRef<GameAction[]>([]);
  const backoffRef = useRef(500);
  const lastGameStateJsonRef = useRef<string | null>(null);
  const [reconnecting, setReconnecting] = useState(false);
  const [muted, setMutedState] = useState<boolean>(() => isMuted());
  // Turn notifications: the player's opt-in, and what the browser allows.
  // Only "on" when both hold; a revoked permission reads as off.
  const [turnNotify, setTurnNotify] = useState<boolean>(() => isTurnNotifyEnabled() && notificationPermission() === 'granted');
  const [notifyPermission, setNotifyPermission] = useState<NotifyPermission>(() => notificationPermission());
  const [chat, setChat] = useState<ChatMessage[]>([]);
  // A join waiting on the player's name (see joinGame): the room and whether
  // entering it should add a history entry.
  const [namePrompt, setNamePrompt] = useState<{ id: string; push: boolean } | null>(null);
  // Who may take their last move back (from the snapshot), and a brief
  // "X took back a move" for the whole table when someone does.
  const [undoSeat, setUndoSeat] = useState<number | null>(null);
  // The finished deal's seed, for its replay; null while a game runs.
  const [replaySeed, setReplaySeed] = useState<string | null>(null);
  // The UTC day when this room's deal is that day's challenge.
  const [dailyDay, setDailyDay] = useState<string | null>(null);
  const [undoNotice, setUndoNotice] = useState<{ id: number; player: number } | null>(null);
  const undoNoticeTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  // The most recent server-side rejection, e.g. "that combo isn't legal" or
  // "not enough to cover the damage". null once dismissed or timed out.
  const [actionError, setActionError] = useState<{ id: number; action: string; message: string } | null>(null);
  const actionErrorIdRef = useRef(0);
  const actionErrorTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const onActionError = useCallback((action: string, message: string) => {
    if (actionErrorTimerRef.current) clearTimeout(actionErrorTimerRef.current);
    const id = ++actionErrorIdRef.current;
    setActionError({ id, action, message });
    actionErrorTimerRef.current = setTimeout(() => {
      setActionError(current => (current?.id === id ? null : current));
    }, 4000);
  }, []);

  const dismissActionError = useCallback(() => {
    if (actionErrorTimerRef.current) clearTimeout(actionErrorTimerRef.current);
    setActionError(null);
  }, []);
  // Timestamp of the newest message already seen, so the HUD can badge unread
  // ones without the panel being mounted.
  //
  // Deliberately not a count: the server caps history at 100, so once that cap
  // is reached `chat.length` stops growing and a count-based badge would freeze
  // and never report another unread message for the rest of the session.
  const [chatSeenAt, setChatSeenAt] = useState(0);
  // Games whose join request is currently in flight. Joining claims a seat on
  // the server, so a duplicate (React StrictMode double-invokes the URL-join
  // effect, and a user can press Enter twice) must never fire two join calls.
  const joiningRef = useRef<Set<string>>(new Set());
  // Detects the transition into "my turn" so the chime only rings when the
  // turn actually arrives, not on the initial load (e.g. you created the game).
  const wasMyTurnRef = useRef<boolean | null>(null);
  // Pending activeEffects expiry timers, so they don't fire after unmount.
  const effectTimersRef = useRef<ReturnType<typeof setTimeout>[]>([]);
  // Combat-effect ids were Date.now() + 1..4, so two batches raised within a
  // few milliseconds of each other overlapped: duplicate React keys, and one
  // batch's expiry filter removing the other's effects. A counter can't collide.
  const effectIdRef = useRef(0);
  // The board's delayed mirror and the newest server state, mirrored into refs
  // because `applyServerState` runs from a socket event rather than a render:
  // a captured value would be stale by the time a frame arrives.
  const localStateRef = useRef<GameState | null>(null);
  const serverStateRef = useRef<GameState | null>(null);
  // The defeat being held, by its flight id; null when the board is current.
  // A ref beside `boardHeld` for the same reason as the two above.
  const heldDefeatRef = useRef<number | null>(null);
  // Timers for an in-progress defeat transition, so whatever ends it early can
  // cancel them.
  const transitionTimersRef = useRef<ReturnType<typeof setTimeout>[]>([]);

  const clearTransitionTimers = useCallback(() => {
    transitionTimersRef.current.forEach(clearTimeout);
    transitionTimersRef.current = [];
  }, []);

  /**
   * Single place that advances the board, keeping state and ref in step. The
   * board is current again, so any hold is over: its timers, preview and
   * flight go with it (flight landed, final king committed, new deal, undo,
   * exit).
   */
  const commitLocalState = useCallback((gs: GameState | null) => {
    clearTransitionTimers();
    localStateRef.current = gs;
    setLocalGameState(gs);
    heldDefeatRef.current = null;
    setBoardHeld(false);
    setKillingBlow(null);
    setDefeatFlight(null);
  }, [clearTransitionTimers]);

  useEffect(() => () => {
    effectTimersRef.current.forEach(clearTimeout);
    effectTimersRef.current = [];
    transitionTimersRef.current.forEach(clearTimeout);
    transitionTimersRef.current = [];
    if (actionErrorTimerRef.current) clearTimeout(actionErrorTimerRef.current);
  }, []);

  const isMyTurn = localGameState?.current_player_index === myPlayerId;
  const isSolo = localGameState?.players.length === 1;
  // A member seated beyond the active game's player count watches the game.
  const isSpectator = isWatching(localGameState !== null, myPlayerId, localGameState?.players.length ?? 0);

  // Audio can only be started from a user gesture, and the chime fires from a
  // state update — never a gesture. Arm the context on the first interaction
  // with the page so the chime can actually sound later.
  useEffect(() => installAudioUnlock(), []);

  // Whether the browser will actually let the chime play. False until the
  // page has been interacted with since it loaded, and again if the browser
  // or OS suspends audio later.
  const [audioReady, setAudioReady] = useState<boolean>(() => isAudioReady());
  // iPhone in a Safari tab: turn alerts need the game on the Home Screen.
  const [homeScreenTipOpen, setHomeScreenTipOpen] = useState<boolean>(
    () => needsHomeScreenForAlerts() && !isHomeScreenTipDismissed(),
  );
  const closeHomeScreenTip = useCallback(() => {
    dismissHomeScreenTip();
    setHomeScreenTipOpen(false);
  }, []);
  useEffect(() => onAudioReadyChange(setAudioReady), []);

  // Ring the bell when the turn arrives, so the next player knows they're up
  // without watching the screen. See `shouldRingTurnChime` for the rule.
  useEffect(() => {
    if (!localGameState || myPlayerId === null) return;
    const prev = wasMyTurnRef.current;
    wasMyTurnRef.current = isMyTurn;
    // An undo hands the turn back to the player who pressed Undo - it isn't
    // news to them, so no bell.
    const turnJustArrived = shouldRingTurnChime(prev, isMyTurn, isSolo) && undoneBy(localGameState) !== myPlayerId;
    if (turnJustArrived) playBellChime();
    // Same trigger, for a player who has switched away and may not hear the
    // chime - see `shouldNotifyTurn`.
    if (shouldNotifyTurn(turnJustArrived, document.hidden, turnNotify, notificationPermission())) {
      void showTurnNotification(gameId ? `Room ${gameId}: the table is waiting on you.` : 'The table is waiting on you.');
    }
    // turnNotify and gameId are read, not reacted to: the trigger is the turn change.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [localGameState, myPlayerId, isMyTurn, isSolo]);

  // Keep the server's push subscription for this room in step with the
  // toggle: registered while notifications are on (so the turn reaches a
  // suspended page, e.g. on iOS), withdrawn when they're switched off. Re-run
  // per room, since a subscription is stored per room and member. The server
  // knows the member from the profile cookie.
  useEffect(() => {
    if (!gameId || myPlayerId === null) return;
    void syncPushSubscription(gameId, turnNotify);
  }, [gameId, myPlayerId, turnNotify]);

  // Once the player is back on the page the notification has done its job.
  useEffect(() => {
    const onVisible = () => { if (!document.hidden) void clearTurnNotification(); };
    document.addEventListener('visibilitychange', onVisible);
    return () => document.removeEventListener('visibilitychange', onVisible);
  }, []);

  // Flash the tab title while it's our turn and the tab is unfocused, so a
  // player in another tab notices. Stops as soon as the tab gets focus.
  useEffect(() => {
    if (!isMyTurn) {
      document.title = BASE_TITLE;
      return;
    }
    let flashing = false;
    const tick = () => {
      if (document.hasFocus()) {
        document.title = BASE_TITLE;
        return;
      }
      flashing = !flashing;
      document.title = flashing ? YOUR_TURN_TITLE : BASE_TITLE;
    };
    tick();
    const interval = setInterval(tick, 1000);
    const onFocus = () => { document.title = BASE_TITLE; };
    window.addEventListener('focus', onFocus);
    return () => {
      clearInterval(interval);
      window.removeEventListener('focus', onFocus);
      document.title = BASE_TITLE;
    };
  }, [isMyTurn]);

  // Ends the hold on a defeat, on the newest server state: others may have
  // chatted or played since the kill. The overlay and the safety timer both
  // report the landing, so only the first one for this defeat counts.
  const finishDefeatFlight = useCallback((defeatId: number) => {
    const server = serverStateRef.current;
    if (heldDefeatRef.current !== defeatId || !server) return;
    commitLocalState(server);
    if (server.status !== 'InProgress') setShowGameOver(true);
  }, [commitLocalState]);

  /**
   * Applies a freshly-received server state to the board.
   *
   * Called from the socket handler (and the REST responses that seed a session)
   * rather than from an effect watching server state. The trigger is genuinely an
   * external event, not a render, which is where React wants this work — and it
   * means the delayed mirror is no longer driven by a render cycle.
   *
   * `localGameState` deliberately lags the server so the board can keep showing
   * a defeated enemy while its card flies to a pile. Previous state is read from
   * a ref because this runs in an event, not a render, so a captured value would
   * be stale.
   */
  const applyServerState = useCallback((next: GameState) => {
    const prev = localStateRef.current;
    const update = boardUpdate(prev, next, heldDefeatRef.current !== null);
    // The hold runs on; `finishDefeatFlight` shows the newest state.
    if (update === 'wait') return;
    if (prev) {
        if (update === 'new-deal') {
            // A brand-new deal replaced this game (New Game / Play Again):
            // snap to the fresh board instead of animating a defeat flight.
            commitLocalState(next);
            setSelectedIndices([]);
            if (next.status !== 'InProgress') setShowGameOver(true);
            return;
        }
        if (update === 'undo') {
            // Taking a move back isn't combat: health going back up, cards
            // returning to a hand or a shrinking Tavern must not play as a
            // heal or a draw. Just show the board as it was, and say why.
            const player = undoneBy(next);
            if (player !== null) {
                if (undoNoticeTimerRef.current) clearTimeout(undoNoticeTimerRef.current);
                const id = ++effectIdRef.current;
                setUndoNotice({ id, player });
                undoNoticeTimerRef.current = setTimeout(() => {
                    setUndoNotice(current => (current?.id === id ? null : current));
                }, 2500);
            }
            commitLocalState(next);
            return;
        }
        const effects: CombatEffect[] = [];
        const nextEffectId = () => ++effectIdRef.current;
        if (update === 'hold' && prev.active_enemy) {
            // An enemy was just defeated (a new one appeared). Show the killing blow
            // over the old enemy's health before it flies away.
            const blow = calculateBlowDamage(next.last_played ?? [], prev.active_enemy);
            if (blow > 0) effects.push({ id: nextEffectId(), suit: 'Clubs', value: `-${blow}`, type: 'damage' });
        } else if (next.active_enemy && prev.active_enemy) {
            const damage = prev.active_enemy.current_health - next.active_enemy.current_health;
            if (damage > 0) effects.push({ id: nextEffectId(), suit: 'Clubs', value: `-${damage}`, type: 'damage' });
        }
        if (next.shield_value > prev.shield_value) {
            effects.push({ id: nextEffectId(), suit: 'Spades', value: `+${next.shield_value - prev.shield_value}`, type: 'shield' });
        }
        if (next.tavern_deck.length > prev.tavern_deck.length && next.discard_pile.length < prev.discard_pile.length) {
            effects.push({ id: nextEffectId(), suit: 'Hearts', value: `+${next.tavern_deck.length - prev.tavern_deck.length}`, type: 'heal' });
        }
        const isJester = next.last_played?.some(c => c.rank === 'Joker');
        const totalHand = (gs: GameState) => gs.players.reduce((sum, p) => sum + p.hand.length, 0);
        if (!isJester && totalHand(next) > totalHand(prev)) {
            effects.push({ id: nextEffectId(), suit: 'Diamonds', value: `+${totalHand(next) - totalHand(prev)}`, type: 'draw' });
        }
        if (effects.length > 0) {
            setActiveEffects(prevEffects => [...prevEffects, ...effects]);
            const timer = setTimeout(() => {
                setActiveEffects(prevEffects => prevEffects.filter(e => !effects.find(ne => ne.id === e.id)));
                effectTimersRef.current = effectTimersRef.current.filter(t => t !== timer);
            }, 1200);
            effectTimersRef.current.push(timer);
        }
    }
    
    if (prev?.active_enemy && (update === 'hold' || update === 'hold-final')) {
        const defeatId = ++effectIdRef.current;
        heldDefeatRef.current = defeatId;
        setBoardHeld(true);
        // Picked from the hand as it was before the kill.
        setSelectedIndices([]);
        if (next.last_played && next.last_played.length > 0) {
            // `prev` is the board the killing play was made on, so its current
            // player is the one who made it - `next` has already moved the turn on.
            setKillingBlow({ cards: next.last_played, player: prev.current_player_index });
        }

        if (update === 'hold-final') {
            // Win over the final king: no next enemy, so there is nothing to fly to.
            transitionTimersRef.current.push(setTimeout(() => finishDefeatFlight(defeatId), DEFEAT_BLOW_MS));
            return;
        }

        // A defeat: hold the killing blow briefly, then let the defeated card
        // (rendered as a full-screen overlay in App) fly from the enemy's rect
        // to the destination pile's rect. The local state swap waits for the
        // card to land, so the board keeps showing the old (defeated) enemy
        // until the flight commits.
        const flight: DefeatFlight = {
            id: defeatId,
            card: prev.active_enemy.card,
            dest: next.last_enemy_fate === 'Tavern' ? 'tavern' : 'discard',
            flying: false,
        };
        setDefeatFlight(flight);
        const swapTimer = setTimeout(() => {
            // The defeated enemy is still mounted right now, and the pile slots
            // are always present, so we can measure both and drive a plain
            // animated flight that does not depend on layoutId projection.
            const enemyEl = document.querySelector('[data-testid="enemy-card"]');
            const destEl = document.querySelector(flight.dest === 'tavern' ? '[data-testid="tavern-slot"]' : '[data-testid="discard-slot"]');
            const from = enemyEl?.getBoundingClientRect();
            const to = destEl?.getBoundingClientRect();
            setDefeatFlight(f => (f?.id === flight.id ? {
                ...f,
                flying: true,
                from: from ? { x: from.x, y: from.y, width: from.width, height: from.height } : undefined,
                to: to ? { x: to.x + to.width / 2 - 14, y: to.y + to.height / 2 - 20, width: 28, height: 40 } : undefined,
            } : f));
        }, DEFEAT_BLOW_MS);
        // Safety net: land the card even if the overlay's animation never
        // reports completion (e.g. element re-mounted mid-flight).
        const safetyTimer = setTimeout(() => finishDefeatFlight(defeatId), DEFEAT_BLOW_MS + DEFEAT_FLIGHT_MS + 250);
        transitionTimersRef.current.push(swapTimer, safetyTimer);
        return;
    }

    commitLocalState(next);
    if (next.status !== 'InProgress') setShowGameOver(true);
  }, [commitLocalState, finishDefeatFlight]);


  const labPath = useRef('');
  const labPending = useRef(false);
  const loadLab = useCallback(async (path: string) => {
    if (labPending.current) return;
    labPending.current = true;
    try {
      const game = await labState(path);
      labPath.current = path;
      setGameId('LAB');
      setRoster([{seat: 0, name: 'You'}]);
      setMyPlayerId(0);
      setSelectedIndices([]);
      setUndoSeat(path ? 0 : null);
      serverStateRef.current = game;
      dismissActionError();
      applyServerState(game);
    } catch (error) {
      if (!path) window.alert(String(error));
      else onActionError('Challenge', (error as Error).message);
    } finally {
      labPending.current = false;
    }
  }, [applyServerState, dismissActionError, onActionError]);

  // connectWebSocket and scheduleReconnect call each other. Routing the back
  // edge through a ref lets scheduleReconnect be declared first, so it is no
  // longer used before it is declared — which previously only worked because
  // `onclose` happens to fire asynchronously, well after the declaration ran.
  const connectRef = useRef<() => void>(() => {});

  const scheduleReconnect = useCallback(() => {
    if (intentionalCloseRef.current) return;
    reconnectTimerRef.current = setTimeout(() => {
      reconnectTimerRef.current = null;
      connectRef.current();
    }, backoffRef.current);
  }, []);

  const connectWebSocket = useCallback(() => {
    const id = gameId;
    if (!id || intentionalCloseRef.current) return;
    // Identity rides in the profile cookie, which the browser sends with the
    // socket (same origin): the server finds this browser's seat from it. The
    // page holds no secret. A seat token saved by an older version of the page
    // is sent this once - the server links it to the cookie - and then dropped
    // (see onState).
    const legacyToken = readLegacyToken(id);
    const socket = new WebSocket(`${WS_BASE}/api/ws/${id}${legacyToken ? `?token=${encodeURIComponent(legacyToken)}` : ''}`);
    ws.current = socket;
    // A socket we have already moved on from can still deliver a frame that was
    // in flight when we closed it. Applying it overwrites the room we just
    // switched to with the one we left — which is exactly the "sucked back into
    // the game I just left" symptom. Ignore anything from a superseded socket.
    const isStale = () => ws.current !== socket;
    const onState = (payload: RoomSnapshot) => {
      gameConnectedRef.current = true;
      reconnectingRef.current = false;
      setReconnecting(false);
      backoffRef.current = 500;
      if (reconnectTimerRef.current) {
        clearTimeout(reconnectTimerRef.current);
        reconnectTimerRef.current = null;
      }
      const receivedJson = JSON.stringify(payload);
      // If the server was asleep, the state we just received is identical to
      // what we were already showing, so any buffered actions are still
      // valid — replay them. If another client played while we were away,
      // the state advanced and the stale buffer is discarded instead.
      const replay = decideBufferedActionsToReplay(
        bufferedActionsRef.current,
        receivedJson,
        lastGameStateJsonRef.current,
      );
      bufferedActionsRef.current = [];
      for (const action of replay) {
        ws.current?.send(JSON.stringify(action));
      }
      lastGameStateJsonRef.current = receivedJson;
      serverStateRef.current = payload.game;
      setRoster(payload.members);
      setChat(payload.chat ?? []);
      setUndoSeat(payload.undo_seat ?? null);
      setReplaySeed(payload.replay_seed ?? null);
      setDailyDay(payload.daily ?? null);
      // The server decides which seat this connection holds (from the cookie);
      // a re-deal can move it, so this always wins. Guarded so an older server
      // that omits the field doesn't wipe it.
      if (payload.you !== undefined) {
        setMyPlayerId(payload.you);
        // The server has linked any old saved token to the cookie by now.
        if (legacyToken && payload.you !== null) forgetLegacyToken(id);
      }
      applyServerState(payload.game);
    };
    socket.onmessage = (event) => {
      if (isStale()) return;
      // A malformed frame must not take the handler (and the socket) down.
      let msg: unknown;
      try {
        msg = JSON.parse(event.data);
      } catch {
        return;
      }
      if (msg && typeof msg === 'object' && (msg as { type?: string }).type === 'State') {
        onState((msg as { payload: RoomSnapshot }).payload);
        return;
      }
      if (msg && typeof msg === 'object' && (msg as { type?: string }).type === 'Error') {
        const { action: failedAction, message } = (msg as { payload: { action: string; message: string } }).payload;
        onActionError(failedAction, message);
        return;
      }
      // Untagged frame: only accept it if it actually looks like a snapshot,
      // rather than casting whatever arrived straight into state.
      if (msg && typeof msg === 'object' && 'game' in msg && 'members' in msg) {
        onState(msg as RoomSnapshot);
      }
    };
    socket.onclose = () => {
      if (isStale() || intentionalCloseRef.current) return;
      // The server stopped itself (idle) or restarted. Resume invisibly:
      // retry with backoff; on success the server sends State and we continue.
      reconnectingRef.current = true;
      setReconnecting(true);
      backoffRef.current = Math.min(backoffRef.current * 1.5, 8000);
      scheduleReconnect();
    };
  }, [gameId, scheduleReconnect, applyServerState, onActionError]);

  useEffect(() => {
    connectRef.current = connectWebSocket;
  }, [connectWebSocket]);

  useEffect(() => {
    if (lab) return;
    if (gameId) {
      gameConnectedRef.current = false;
      intentionalCloseRef.current = false;
      bufferedActionsRef.current = [];
      backoffRef.current = 500;
      lastGameStateJsonRef.current = null;
      wasMyTurnRef.current = null;
      connectWebSocket();
    }
    return () => {
      intentionalCloseRef.current = true;
      reconnectingRef.current = false;
      setReconnecting(false);
      if (reconnectTimerRef.current) {
        clearTimeout(reconnectTimerRef.current);
        reconnectTimerRef.current = null;
      }
      if (ws.current) {
        ws.current.close();
        ws.current = null;
      }
    };
  }, [gameId, connectWebSocket]);

  useEffect(() => {
    if (!gameId) return;
    const interval = setInterval(() => {
      if (ws.current?.readyState === WebSocket.OPEN && gameConnectedRef.current) {
        ws.current.send(JSON.stringify({ type: 'Ping' }));
      }
    }, 30000);
    return () => clearInterval(interval);
  }, [gameId]);

  const sortedHand = useMemo(() => {
    if (!localGameState || myPlayerId === null || !localGameState.players[myPlayerId]) return [];
    const handWithIndices = localGameState.players[myPlayerId].hand.map((card, index) => ({ card, originalIndex: index }));
    return handWithIndices.sort((a, b) => {
      const suitA = a.card.suit ? suitOrder.indexOf(a.card.suit) : -1;
      const suitB = b.card.suit ? suitOrder.indexOf(b.card.suit) : -1;
      if (suitA !== suitB) return suitA - suitB;
      return getRankValue(a.card.rank) - getRankValue(b.card.rank);
    });
  }, [localGameState, myPlayerId]);

  const currentTierEnemies = useMemo(() => {
    if (!localGameState?.active_enemy) return [];
    const currentRank = localGameState.active_enemy.card.rank;
    return localGameState.castle_deck.filter(c => JSON.stringify(c.rank) === JSON.stringify(currentRank)).sort((a, b) => {
        const suitA = a.suit ? suitOrder.indexOf(a.suit) : -1;
        const suitB = b.suit ? suitOrder.indexOf(b.suit) : -1;
        return suitA - suitB;
    });
  }, [localGameState]);

  const currentDiscardValue = useMemo(() => {
    if (myPlayerId === null || !localGameState || !localGameState.players[myPlayerId]) return 0;
    return selectedIndices.reduce((sum, idx) => {
        const card = localGameState.players[myPlayerId!].hand[idx];
        return sum + (card ? getAttackValue(card) : 0);
    }, 0);
  }, [selectedIndices, localGameState, myPlayerId]);

  const damageNeeded = useMemo(() => {
    if (typeof localGameState?.phase === 'object' && 'AwaitingDiscard' in localGameState.phase) {
        return localGameState.phase.AwaitingDiscard.damage_to_take;
    }
    return 0;
  }, [localGameState]);

  const discardRemaining = Math.max(0, damageNeeded - currentDiscardValue);

  // A seat that no longer exists on this table (e.g. a 4-player game was reset
  // to 2) must not be used to index into `players`.
  const seatedPlayer = (myPlayerId !== null && localGameState?.players[myPlayerId]) || null;

  // Whether this seat may start a new deal. Mirrors the server's own check
  // (Member.host) so the button reflects reality instead of firing a request
  // the server will silently drop. Defaults to false while the roster is still
  // loading, or for a server old enough not to send `host` at all.
  const isHost = useMemo(
    () => myPlayerId !== null && roster.some(m => m.seat === myPlayerId && m.host === true),
    [roster, myPlayerId]
  );

  /**
   * No yielding when every other player yielded on their most recent turn. The server enforces it too, but it rejects silently, so
   * the button has to know.
   */
  const canYield = useMemo(() => {
    if (!localGameState) return false;
    const playerCount = localGameState.players.length;
    if (playerCount <= 1) return false;
    return (localGameState.consecutive_yields ?? 0) + 1 < playerCount;
  }, [localGameState]);

  const isImmuneWarning = useMemo(() => {
    if (!localGameState?.active_enemy || selectedIndices.length === 0) return false;
    const enemy = localGameState.active_enemy;
    return selectedIndices.some(idx => isSuitImmune(seatedPlayer?.hand[idx]?.suit, enemy));
  }, [selectedIndices, localGameState, seatedPlayer]);

  /** Starts a room; `daily` deals today's challenge for that table size. */
  const createGame = async (numPlayers: number, daily = false) => {
    const playerName = localStorage.getItem('kingkiller_player_name') || '';
    setChat([]); setChatSeenAt(0);
    let res: Response;
    try {
      res = await apiPostJson('/api/game', { num_players: numPlayers, player_name: playerName || undefined, daily });
    } catch (error) {
      alert(unreachableMessage(error));
      return;
    }
    if (!res.ok) {
      // Without this the app set gameId to undefined and bounced back to the
      // menu with no explanation. The server now says why (bad player count,
      // for instance); fall back to a generic message if it didn't.
      alert(await readApiErrorMessage(res, 'Could not start a game. Please try again.'));
      return;
    }
    const data = await res.json();
    setGameId(data.id); setRoster(data.state.members); setMyPlayerId(0);
    serverStateRef.current = data.state.game;
    applyServerState(data.state.game);
    // Nothing to keep: the response set this browser's profile cookie, and
    // that is what holds seat 0 from here on.
    setUrlGameId(data.id);
  };

  // pushState, not replaceState: entering and leaving a game each add a history
  // entry, so the browser Back button steps back into the game you just left
  // instead of navigating out of the app entirely.
  const setUrlGameId = (id: string, push = true) => {
    const url = new URL(window.location.href);
    url.searchParams.set('game', id);
    if (push) window.history.pushState(null, '', url);
    else window.history.replaceState(null, '', url);
  };

  const clearUrlGameId = (push = true) => {
    const url = new URL(window.location.href);
    url.searchParams.delete('game');
    if (push) window.history.pushState(null, '', url);
    else window.history.replaceState(null, '', url);
  };

  const joinGame = async (input: string, push = true) => {
    const cleanId = input.trim().toUpperCase();
    let id = cleanId;
    if (cleanId.startsWith('HTTP')) {
      const params = new URLSearchParams(new URL(cleanId).search);
      id = params.get('game')?.toUpperCase() ?? '';
    }
    if (!id) return;
    if (joiningRef.current.has(id)) return; // already claiming a seat for this game
    joiningRef.current.add(id);
    try {
      const res = await apiFetch(`/api/game/${id}`);
      if (!res.ok) {
        alert(await readApiErrorMessage(res, 'Game not found.'));
        return;
      }
      const snap = await res.json() as RoomSnapshot;

      // Already seated here (the server knows this browser by its profile
      // cookie, and says so in `you`), or holding a seat token an older page
      // saved: come back to that seat without joining again.
      const legacySeat = readLegacyToken(id) ? parseSeat(localStorage.getItem(`seat_${id}`)) : null;
      const seat = snap.you ?? legacySeat;
      if (seat !== null && seat !== undefined) {
        setChat([]); setChatSeenAt(0);
        setGameId(id);
        serverStateRef.current = snap.game;
        applyServerState(snap.game);
        setRoster(snap.members);
        setMyPlayerId(seat);
        setUrlGameId(id, push);
        return;
      }

      // A fresh join is when the table learns who you are. Joining nameless
      // used to leave you as "P2" on everyone's roster until you found the
      // rename button, so ask first; the prompt calls back into joinGame.
      const playerName = localStorage.getItem('kingkiller_player_name')?.trim() || '';
      if (!playerName) {
        setNamePrompt({ id, push });
        return;
      }
      const joinRes = await apiPostJson(`/api/game/${id}/join`, { name: playerName });
      if (joinRes.ok) {
        const data = await joinRes.json();
        setChat([]); setChatSeenAt(0);
        setGameId(id);
        serverStateRef.current = snap.game;
        applyServerState(snap.game);
        setRoster(snap.members);
        setMyPlayerId(data.seat_index);
        setUrlGameId(id, push);
      } else {
        alert(await readApiErrorMessage(joinRes, 'Could not join the game. Please try again.'));
      }
    } catch (error) {
      // No answer at all (offline, or the time limit in api.ts).
      alert(unreachableMessage(error));
    } finally {
      joiningRef.current.delete(id);
    }
  };

  /** Finishes a join that stopped to ask for a name. */
  const joinWithName = (name: string) => {
    const trimmed = name.trim();
    if (!trimmed || !namePrompt) return;
    localStorage.setItem('kingkiller_player_name', trimmed);
    setNamePrompt(null);
    void joinGame(namePrompt.id, namePrompt.push);
  };

  /** Backs out of a join at the name prompt, to the main menu. */
  const cancelNamePrompt = () => {
    setNamePrompt(null);
    clearUrlGameId(false);
  };

  useEffect(() => {
    const params = new URLSearchParams(window.location.search);
    const gameParam = params.get('game')?.toUpperCase();
    // Joining from the page's own URL on load. joinGame only sets state after
    // its first network call returns, never synchronously in this effect,
    // which the compiler can't see through the async function.
    // eslint-disable-next-line react-hooks/set-state-in-effect
    if (lab) void loadLab('');
    else if (gameParam) void joinGame(gameParam);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Keep the live game id readable from the popstate listener without making
  // the listener depend on it (it is installed once).
  const gameIdRef = useRef<string | null>(null);
  useEffect(() => { gameIdRef.current = gameId; }, [gameId]);

  /** Actions that leave the board alone, so they must not discard a selection
   *  the player is still building. Sending a chat message or renaming yourself
   *  used to silently clear the cards you had just picked out. */
  const KEEPS_SELECTION: GameAction['type'][] = ['SendChat', 'SetName'];

  const sendAction = (action: GameAction) => {
    // The buttons are off during a hold; this catches any other way in.
    if (heldDefeatRef.current !== null && !allowedDuringHold(action.type)) return;
    if (lab) {
      if (action.type === 'Reset') location.reload();
      if (action.type === 'Undo') void loadLab(labPath.current.replace(/[pd]\d+\.$/, ''));
      if (action.type === 'PlayCards' || action.type === 'DiscardCards') {
        if (localGameState !== serverStateRef.current) return;
        const step = action.type === 'PlayCards' ? 'p' : 'd';
        void loadLab(labPath.current + step + [...action.payload.indices].sort().join('') + '.');
      }
      return;
    }
    if (ws.current?.readyState === WebSocket.OPEN) {
      ws.current.send(JSON.stringify(action));
    } else {
      // Socket is down (server asleep/restarting). Queue until the reconnect
      // arrives; the onState handler replays the buffer if nothing moved.
      bufferedActionsRef.current.push(action);
    }
    if (!KEEPS_SELECTION.includes(action.type)) setSelectedIndices([]);
  };

  // Persist the player's name locally AND broadcast it to the table, so
  // everyone (including a player who only joined a game) can pick a name.
  const renamePlayer = (name: string) => {
    const trimmed = name.trim();
    if (!trimmed) return;
    localStorage.setItem('kingkiller_player_name', trimmed);
    if (myPlayerId !== null) sendAction({ type: 'SetName', payload: { seat: myPlayerId, name: trimmed } });
  };

  const sendChat = (text: string) => {
    const trimmed = text.trim();
    if (!trimmed) return;
    sendAction({ type: 'SendChat', payload: { text: trimmed } });
  };

  const toggleMute = useCallback(() => {
    const next = !isMuted();
    setMuted(next);
    setMutedState(next);
    // Unmuting happens inside a click, which is a real user gesture: ring once
    // so the player hears the level and the audio context is armed at the same
    // moment, rather than on some later turn change.
    if (!next) playBellChime();
  }, []);

  // From the "tap to turn on sound" hint. The tap itself is the gesture the
  // browser wants (the window listener in installAudioUnlock resumes audio on
  // pointerdown); ring once so the player hears that it worked.
  const enableSound = useCallback(() => playBellChime(), []);

  // Must run from the click itself: browsers only show the permission prompt
  // for a user gesture.
  const toggleTurnNotify = useCallback(async () => {
    if (turnNotify) {
      disableTurnNotify();
      setTurnNotify(false);
      return;
    }
    const permission = await enableTurnNotify();
    setNotifyPermission(permission);
    setTurnNotify(permission === 'granted');
  }, [turnNotify]);

  const chooseNextPlayer = (index: number) => {
    sendAction({ type: 'ChooseNextPlayer', payload: { index } });
  };

  const toggleCard = (originalIndex: number) => {
    if (!localGameState || myPlayerId === null || boardHeld) return;
    if (localGameState.phase === 'AwaitingNextPlayer') return;
    const card = localGameState.players[myPlayerId].hand[originalIndex];
    if (!card) return;
    if (selectedIndices.includes(originalIndex)) {
      setSelectedIndices(prev => prev.filter(i => i !== originalIndex));
    } else {
      const cSel = selectedIndices.map(idx => localGameState.players[myPlayerId!].hand[idx]).filter(Boolean) as CardType[];
      if (isSelectionValid(card, cSel, localGameState.phase)) setSelectedIndices(prev => [...prev, originalIndex]);
    }
  };

  const copyId = () => {
    if (gameId) {
      navigator.clipboard.writeText(`${window.location.origin}?game=${gameId}`);
      setCopySuccess(true); setTimeout(() => setCopySuccess(false), 2000);
    }
  };

  // `push` is false when the browser itself navigated (popstate) — the history
  // entry already exists and pushing another would break Forward.
  const exitToMenu = (push = true) => {
    intentionalCloseRef.current = true;
    reconnectingRef.current = false;
    if (reconnectTimerRef.current) {
      clearTimeout(reconnectTimerRef.current);
      reconnectTimerRef.current = null;
    }
    bufferedActionsRef.current = [];
    backoffRef.current = 500;
    if (ws.current) {
      ws.current.close();
      ws.current = null;
    }
    clearUrlGameId(push);
    // The token deliberately survives leaving: it is what lets you come back to
    // the same seat. Dropping it would force a fresh join, and the old member
    // still holds your seat, so you would return as a spectator.
    serverStateRef.current = null;
    commitLocalState(null);
    setGameId(null); setRoster([]); setMyPlayerId(null); setSelectedIndices([]);
    setReconnecting(false);
    // Without this the next room shows the previous room's conversation until
    // its first snapshot lands, and the seen-marker carries over with it.
    setChat([]); setChatSeenAt(0);
    setUndoSeat(null); setUndoNotice(null);
  };

  useEffect(() => {
    const onPop = () => {
      const param = new URLSearchParams(window.location.search).get('game')?.toUpperCase() || null;
      if (param && param !== gameIdRef.current) void joinGame(param, false);
      else if (!param && gameIdRef.current) exitToMenu(false);
    };
    window.addEventListener('popstate', onPop);
    return () => window.removeEventListener('popstate', onPop);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const restartTable = () => { sendAction({ type: 'Reset' }); setShowGameOver(false); };

  const startNewGame = (numPlayers: number) => {
    sendAction({ type: 'NewGame', payload: { num_players: numPlayers } });
    setShowGameOver(false);
  };

  return {
    gameId, myPlayerId, roster, localGameState, selectedIndices, copySuccess, showGameOver, setShowGameOver, activeEffects,
    defeatFlight, finishDefeatFlight, killingBlow, boardHeld, reconnecting, seatedPlayer, canYield, muted, toggleMute, isHost,
    turnNotify, notifyPermission, toggleTurnNotify,
    // Only worth saying where a chime could ever ring for this player.
    soundBlocked: !audioReady && !muted && !isSolo && !isSpectator && myPlayerId !== null,
    enableSound,
    homeScreenTip: homeScreenTipOpen && !isSolo && !isSpectator && myPlayerId !== null,
    closeHomeScreenTip,
    chat, sendChat, actionError, dismissActionError,
    // The server is the judge (it refuses anyone else); this only decides
    // whether to show the button.
    canUndo: undoSeat !== null && undoSeat === myPlayerId && !isSpectator && !boardHeld,
    undoLastMove: () => sendAction({ type: 'Undo' }),
    replaySeed, dailyDay,
    undoNotice,
    unreadChat: unreadCount(chat, chatSeenAt),
    markChatRead: () => setChatSeenAt(newestSeen(chat, chatSeenAt)),
    sortedHand, currentTierEnemies, currentDiscardValue, damageNeeded, isMyTurn, isSolo, isSpectator, discardRemaining, isImmuneWarning,
    namePromptFor: namePrompt?.id ?? null, joinWithName, cancelNamePrompt,
    createGame, joinGame, sendAction, toggleCard, chooseNextPlayer, copyId, exitToMenu, restartTable, startNewGame, renamePlayer
  };
};
