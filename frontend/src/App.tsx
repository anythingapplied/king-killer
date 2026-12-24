import { choices, lab } from './lab';
/**
 * App.tsx - the main menu and the game screen.
 *
 * Changes:
 * - 2026-12-23: The play of the game and the worst move on the game-over card.
 * - 2026-12-23: The hand and buttons are off while a defeat is shown.
 * - 2026-12-07: Daily challenge from the main menu; badge and board in a challenge game.
 * - 2026-12-07: Replays, from the game-over card and My stats.
 * - 2026-12-05: My stats (personal record) from the main menu.
 * - 2026-12-05: "How to play" (Rules) from the main menu and the game's "?" button.
 */
import React, { useState, useEffect } from 'react';
import { useGameLogic, type DefeatFlight } from './hooks/useGameLogic';
import HUD from './components/HUD';
import Arena from './components/Arena';
import HandArea from './components/HandArea';
import { NO_AUTOFILL } from './noAutofill';
import ActionFooter from './components/ActionFooter';
import GameLog from './components/GameLog';
import Chat from './components/Chat';
import ActionErrorToast from './components/ActionErrorToast';
import Leaderboard from './components/Leaderboard';
import LinkDevice from './components/LinkDevice';
import MyStats from './components/MyStats';
import Replay from './components/Replay';
import PlayOfTheGame from './components/PlayOfTheGame';
import DailyChallenge from './components/DailyChallenge';
import Rules from './components/Rules';
import { canRenderBoard } from './seatState';
import { useMediaQuery } from './hooks/useMediaQuery';
import { undoneBy } from './undo';
import Card from './Card';
import { motion, AnimatePresence } from 'framer-motion';

// Flies the defeated enemy card from its board rect to the tavern/discard pile
// rect as a plain full-screen overlay (fixed positioning, pointer-transparent).
// Deliberately NOT a layoutId project: framer-motion 12 does not animate
// layoutId handoffs between separate DOM subtrees, so we animate coordinates
// deterministically instead.
const FlightOverlay: React.FC<{ flight: DefeatFlight; onDone: () => void }> = ({ flight, onDone }) => {
    if (!flight.flying || !flight.from || !flight.to) return null;
    return (
        <motion.div
            initial={{ left: flight.from.x, top: flight.from.y, width: flight.from.width, height: flight.from.height, opacity: 1 }}
            animate={{ left: flight.to.x, top: flight.to.y, width: flight.to.width, height: flight.to.height, opacity: 1 }}
            transition={{ duration: 0.55, ease: [0.32, 0.72, 0, 1] }}
            onAnimationComplete={onDone}
            className="fixed z-[150] pointer-events-none"
            style={{ willChange: 'left, top, width, height' }}
            data-testid="flight-overlay"
        >
            <Card card={flight.card} className="w-full h-full shadow-2xl" />
        </motion.div>
    );
};

/**
 * Wide enough to give the log and chat a column of their own beside the board
 * (still leaving the board ~960px at the threshold) instead of covering it.
 * Below this they open as full-screen overlays, one at a time.
 */
const DOCK_PANELS = '(min-width: 1280px)';

const App: React.FC = () => {
    const {
        gameId, myPlayerId, roster, localGameState, selectedIndices, copySuccess, showGameOver, setShowGameOver, activeEffects,
        defeatFlight, finishDefeatFlight, killingBlow, boardHeld, reconnecting, seatedPlayer, canYield, currentTierEnemies, muted, toggleMute, turnNotify, notifyPermission, toggleTurnNotify, soundBlocked, enableSound, homeScreenTip, closeHomeScreenTip, isSpectator, isHost, chat, sendChat, unreadChat, markChatRead, actionError, dismissActionError, canUndo, undoLastMove, undoNotice,
        sortedHand, currentDiscardValue, damageNeeded, isMyTurn, isSolo, discardRemaining, isImmuneWarning,
        namePromptFor, joinWithName, cancelNamePrompt,
        replaySeed, dailyDay, createGame, joinGame, sendAction, toggleCard, chooseNextPlayer, copyId, exitToMenu, restartTable, startNewGame, renamePlayer
    } = useGameLogic();

    const [showLog, setShowLog] = useState(false);
    const [showChat, setShowChat] = useState(false);
    const [playerName, setPlayerName] = useState(() => localStorage.getItem('kingkiller_player_name') || '');
    const [showNewGame, setShowNewGame] = useState(false);
    const [showLeaderboard, setShowLeaderboard] = useState(false);
    const [showLinkDevice, setShowLinkDevice] = useState(false);
    const [showStats, setShowStats] = useState(false);
    // Today's challenge, open on a table size; null when closed.
    const [dailyOpen, setDailyOpen] = useState<number | null>(null);
    // The replay being watched: a room, one of its deals and the move to open on.
    const [replay, setReplay] = useState<{ gameId: string; seed: string; step?: number } | null>(null);
    const [showRules, setShowRules] = useState(false);
    const docked = useMediaQuery(DOCK_PANELS);

    useEffect(() => {
        if (playerName) localStorage.setItem('kingkiller_player_name', playerName);
    }, [playerName]);

    // Keep clearing the badge while the panel is open, not just when it opens -
    // otherwise messages arriving mid-read would stack up as "unread".
    useEffect(() => {
        if (showChat) markChatRead();
        // markChatRead is rebuilt each render; chat.length is the real trigger.
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [showChat, chat.length]);

    // Joining (usually from an invite link) with no name saved: ask before
    // taking the seat, so the table sees a name rather than "P2".
    if (!gameId && namePromptFor) {
        const canJoin = playerName.trim().length > 0;
        return (
            <div className="board-shell flex flex-col items-center justify-center bg-slate-900 text-white p-4 text-center overflow-y-auto">
                <form
                    data-testid="name-prompt"
                    onSubmit={(e) => { e.preventDefault(); if (canJoin) joinWithName(playerName); }}
                    className="bg-slate-800 p-5 sm:p-8 rounded-3xl shadow-2xl w-full max-w-md border border-slate-700"
                >
                    <h1 className="text-lg sm:text-xl font-bold mb-1 text-slate-300">Join game {namePromptFor}</h1>
                    <p className="t-label text-slate-400 mb-4 sm:mb-6">What should the table call you?</p>
                    <input
                        type="text"
                        {...NO_AUTOFILL}
                        autoFocus
                        aria-label="Your name"
                        placeholder="YOUR NAME"
                        value={playerName}
                        onChange={(e) => setPlayerName(e.target.value)}
                        className="w-full bg-slate-900 border border-slate-700 rounded-2xl py-3 px-4 text-center font-bold focus:ring-2 focus:ring-blue-500 outline-none t-body mb-4 sm:mb-6"
                        maxLength={20}
                    />
                    <button type="submit" disabled={!canJoin} className="w-full bg-blue-600 hover:bg-blue-500 disabled:opacity-40 text-white font-black py-4 rounded-2xl shadow-lg active:scale-95 transition-all text-base sm:text-lg mb-3">
                        Join
                    </button>
                    <button type="button" onClick={cancelNamePrompt} className="t-label text-slate-400 hover:text-slate-200 font-bold uppercase tracking-widest">
                        Back to menu
                    </button>
                </form>
            </div>
        );
    }

    if (!gameId) {
        return (
            <div className="board-shell flex flex-col items-center justify-center bg-slate-900 text-white p-4 text-center overflow-y-auto">
                <motion.h1 
                    initial={{ y: -50, opacity: 0 }} 
                    animate={{ y: 0, opacity: 1 }}
                    className="text-[clamp(2.25rem,11vw,4.5rem)] font-black mb-6 sm:mb-12 italic uppercase tracking-widest text-transparent bg-clip-text bg-gradient-to-br from-blue-400 to-purple-600"
                >
                    KING KILLER
                </motion.h1>
                <div className="bg-slate-800 p-5 sm:p-8 rounded-3xl shadow-2xl w-full max-w-md border border-slate-700">
                    <h2 className="text-lg sm:text-xl font-bold mb-4 sm:mb-6 text-slate-300">New Game</h2>
                    <input
                        type="text"
                        {...NO_AUTOFILL}
                        placeholder="YOUR NAME"
                        value={playerName}
                        onChange={(e) => setPlayerName(e.target.value)}
                        className="w-full bg-slate-900 border border-slate-700 rounded-2xl py-3 px-4 text-center font-bold focus:ring-2 focus:ring-blue-500 outline-none t-body mb-4 sm:mb-6" 
                        maxLength={20}
                    />
                    <div className="grid grid-cols-2 gap-3 sm:gap-4 mb-6 sm:mb-10">
                        {[1, 2, 3, 4].map(n => (
                            <button key={n} onClick={() => createGame(n)} className="bg-blue-600 hover:bg-blue-500 text-white font-black py-4 sm:py-5 rounded-2xl shadow-lg active:scale-95 transition-all text-base sm:text-lg">
                                {n} Player{n > 1 ? 's' : ''}
                            </button>
                        ))}
                    </div>
                    <div className="relative mb-4 sm:mb-6">
                        <div className="absolute inset-0 flex items-center"><div className="w-full border-t border-slate-700"></div></div>
                        <div className="relative flex justify-center"><span className="t-label px-3 bg-slate-800 text-slate-500 font-bold uppercase tracking-widest">or join room</span></div>
                    </div>
                    <input
                        type="text"
                        {...NO_AUTOFILL}
                        placeholder="PASTE GAME LINK"
                        className="w-full bg-slate-900 border border-slate-700 rounded-2xl py-4 sm:py-5 px-4 text-center font-mono focus:ring-2 focus:ring-blue-500 outline-none uppercase text-base sm:text-lg" 
                        onKeyDown={(e) => { if (e.key === 'Enter') joinGame(e.currentTarget.value.trim()); }}
                    />
                </div>
                <button
                    onClick={() => setDailyOpen(1)}
                    data-testid="daily-open"
                    className="t-label mt-4 sm:mt-6 bg-amber-600 hover:bg-amber-500 border border-amber-400 text-white font-black px-6 py-3 rounded-full uppercase tracking-widest"
                >
                    📅 Daily challenge
                </button>
                <button
                    onClick={() => setShowLeaderboard(true)}
                    data-testid="leaderboard-open"
                    className="t-label mt-4 sm:mt-6 bg-slate-800 hover:bg-slate-700 border border-slate-700 text-amber-300 font-black px-6 py-3 rounded-full uppercase tracking-widest"
                >
                    🏆 Leaderboard
                </button>
                <button
                    onClick={() => setShowStats(true)}
                    data-testid="my-stats-open"
                    className="t-micro mt-3 text-slate-400 hover:text-slate-200 font-black uppercase tracking-widest"
                >
                    📊 My stats
                </button>
                <button
                    onClick={() => setShowLinkDevice(true)}
                    data-testid="link-device-open"
                    className="t-micro mt-3 text-slate-400 hover:text-slate-200 font-black uppercase tracking-widest"
                >
                    🔗 Link a device
                </button>
                <button
                    onClick={() => setShowRules(true)}
                    data-testid="rules-open"
                    className="t-micro mt-3 text-slate-400 hover:text-slate-200 font-black uppercase tracking-widest"
                >
                    ❓ How to play
                </button>
                <AnimatePresence>
                    {showLeaderboard && <Leaderboard key="board" onClose={() => setShowLeaderboard(false)} />}
                    {showStats && <MyStats key="stats" onClose={() => setShowStats(false)} onReplay={(gameId, seed) => setReplay({ gameId, seed })} />}
                    {replay && <Replay key="replay" gameId={replay.gameId} seed={replay.seed} startAt={replay.step} onClose={() => setReplay(null)} />}
                    {dailyOpen !== null && (
                        <DailyChallenge key="daily" onClose={() => setDailyOpen(null)} onPlay={(n) => { setDailyOpen(null); void createGame(n, true); }} />
                    )}
                    {showLinkDevice && (
                        <LinkDevice key="link" onClose={() => setShowLinkDevice(false)} onLinked={setPlayerName} />
                    )}
                    {showRules && <Rules key="rules" onClose={() => setShowRules(false)} />}
                </AnimatePresence>
            </div>
        );
    }

    // `seatedPlayer` is null while the state is still arriving AND whenever the
    // stored seat no longer exists on this table, which used to crash the board
    // on `players[myPlayerId].hand`.
    // Split so TypeScript still narrows localGameState for everything below;
    // a boolean-returning helper can't do that on its own.
    if (!localGameState
        || !canRenderBoard(true, myPlayerId, seatedPlayer !== null, localGameState.players.length)) return (
        <div className="board-shell flex flex-col items-center justify-center bg-slate-900 text-white p-4">
            <div className="animate-pulse flex flex-col items-center">
                <div className="text-6xl mb-6">⚔️</div>
                <div className="t-label font-black uppercase tracking-widest text-slate-500 text-center leading-loose">Entering the Castle...</div>
            </div>
        </div>
    );

    const isDiscarding = damageNeeded > 0;

    const logPanel = <GameLog key="log" docked={docked} gameState={localGameState} onClose={() => setShowLog(false)} />;
    const chatPanel = (
        <Chat
            key="chat"
            docked={docked}
            chat={chat}
            myPlayerId={myPlayerId}
            onSend={sendChat}
            onClose={() => setShowChat(false)}
        />
    );

    return (
        // The board keeps its 6xl cap and centring; on wide screens the open
        // log/chat panels take a column to its right instead of covering it.
        <div className="board-shell bg-slate-950 text-slate-100 flex overflow-hidden font-sans">
        <div className="h-full flex-1 min-w-0 grid grid-rows-[auto_minmax(0,1fr)_auto] overflow-hidden max-w-6xl mx-auto">
            <div className={lab ? undefined : "contents"}>
            {lab && <div className="bg-indigo-950 px-2 py-1 text-xs text-white">
                <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
                    <select aria-label="Puzzle" className="rounded bg-indigo-800 p-1 capitalize" value={lab.id}
                        onChange={e => location.assign('?lab=' + e.target.value)}>
                        {choices.map(c => <option key={c.id} value={c.id}>{c.rule} #{c.seed}</option>)}
                    </select>
                    <button className="underline" onClick={() => location.reload()}>Retry</button>
                    <button className="underline disabled:opacity-40" disabled={!canUndo} onClick={undoLastMove}>Undo</button>
                    <span>{lab.text}</span>
                </div>
                <div className="mt-1 text-indigo-100">K♥ → K♦ · Worst draw · Tavern (unordered) {localGameState.tavern_deck.length > 3 ? localGameState.tavern_deck.length + ' cards' : localGameState.tavern_deck.map(c =>
                    (typeof c.rank === 'string' ? c.rank[0] : c.rank.Number) + (c.suit ? {Hearts:'♥', Diamonds:'♦', Spades:'♠', Clubs:'♣'}[c.suit] : '')
                ).join(' ') || 'empty'}</div>
            </div>}
            <HUD 
                gameId={gameId}
                dailyDay={dailyDay}
                myPlayerId={myPlayerId}
                gameState={localGameState}
                roster={roster}
                isSpectator={isSpectator}
                copySuccess={copySuccess}
                activeEffects={activeEffects}
                reconnecting={reconnecting}
                currentTierEnemies={currentTierEnemies}
                muted={muted}
                isHost={isHost}
                onMenuClick={() => exitToMenu()}
                onToggleMute={toggleMute}
                onLogClick={() => setShowLog(v => !v)}
                onRulesClick={() => setShowRules(true)}
                onChatClick={() => setShowChat(v => !v)}
                logOpen={showLog}
                chatOpen={showChat}
                canUndo={!lab && canUndo}
                onUndoClick={undoLastMove}
                unreadChat={unreadChat}
                onCopyIdClick={copyId}
                boardHeld={boardHeld}
                onSoloJesterClick={() => sendAction({ type: 'UseSoloJester' })}
                onNewGameClick={() => setShowNewGame(true)}
                onRename={renamePlayer}
                turnNotify={turnNotify}
                notifyPermission={notifyPermission}
                onToggleTurnNotify={() => void toggleTurnNotify()}
                soundBlocked={soundBlocked}
                onEnableSound={enableSound}
                homeScreenTip={homeScreenTip}
                onCloseHomeScreenTip={closeHomeScreenTip}
            />

            </div>
            {/* Arena Row */}
            <Arena 
                gameState={localGameState}
                activeEffects={activeEffects}
                isImmuneWarning={isImmuneWarning}
                isDiscarding={isDiscarding}
                // Only while the defeated enemy is held in place; once its card
                // takes off for the pile the preview would be left floating
                // over an empty spot.
                killingBlow={defeatFlight?.flying ? null : killingBlow}
                // Everyone sees an undo happen, not just a board that jumped back.
                banner={undoNotice && (
                    <motion.div
                        key={undoNotice.id}
                        initial={{ opacity: 0, y: -10 }} animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0 }}
                        data-testid="undo-notice"
                        role="status"
                        className="t-label bg-slate-800/95 border border-slate-600 rounded-full px-4 py-1.5 font-black text-slate-200 shadow-xl whitespace-nowrap"
                    >
                        ↶ {undoNotice.player === myPlayerId
                            ? 'You took back your move'
                            : `${localGameState.players[undoNotice.player]?.name || `Player ${undoNotice.player + 1}`} took back a move`}
                    </motion.div>
                )}
            />

            {/* Controls Row */}
            <div className="flex flex-col bg-slate-900/60 backdrop-blur-xl border-t border-white/5 z-[90]">
                {isSpectator ? (
                    <div data-testid="spectator-bar" className="flex items-center justify-center gap-2 py-6 text-slate-400">
                        <span className="text-lg">👁</span>
                        <span className="t-micro font-black uppercase tracking-widest text-center px-4">You're watching — new games can be started from the HUD</span>
                    </div>
                ) : (
                    <>
                        <HandArea 
                            sortedHand={sortedHand}
                            maxHandSize={localGameState.max_hand_size}
                            isMyTurn={isMyTurn}
                            boardHeld={boardHeld}
                            selectedIndices={selectedIndices}
                            damageNeeded={damageNeeded}
                            currentDiscardValue={currentDiscardValue}
                            phase={localGameState.phase}
                            enemySuit={localGameState.active_enemy?.card.suit || null}
                            isJesterActive={localGameState.active_enemy?.is_jester_active || false}
                            onCardClick={toggleCard}
                            actualHand={seatedPlayer?.hand ?? []}
                            currentPlayerIndex={localGameState.current_player_index}
                            discardRemaining={discardRemaining}
                            playerNames={localGameState.players.map(p => p.name)}
                            cardsReturning={undoneBy(localGameState) !== null}
                        />

                        <ActionFooter 
                            isMyTurn={isMyTurn && !boardHeld}
                            selectedIndicesCount={selectedIndices.length}
                            damageNeeded={damageNeeded}
                            discardRemaining={discardRemaining}
                            currentDiscardValue={currentDiscardValue}
                            isSolo={isSolo}
                            canYield={canYield}
                            isImmuneWarning={isImmuneWarning}
                            phase={localGameState.phase}
                            players={localGameState.players}
                            myPlayerId={myPlayerId}
                            onAttackClick={() => sendAction({ type: damageNeeded > 0 ? 'DiscardCards' : 'PlayCards', payload: { indices: selectedIndices } })}
                            onYieldClick={() => sendAction({ type: 'Yield' })}
                            onChooseNextPlayer={chooseNextPlayer}
                        />
                    </>
                )}
            </div>

            <ActionErrorToast error={actionError} onDismiss={dismissActionError} />

            {/* Defeated enemy flying to its pile */}
            {defeatFlight && (
                <FlightOverlay flight={defeatFlight} onDone={() => finishDefeatFlight(defeatFlight.id)} />
            )}

            {/* Narrow screens: full-screen overlays. Docked ones render
                beside the board, below. */}
            <AnimatePresence>
                {!docked && showLog && logPanel}
            </AnimatePresence>

            <AnimatePresence>
                {!docked && showChat && chatPanel}
            </AnimatePresence>

            <AnimatePresence>
                {showRules && <Rules key="rules" onClose={() => setShowRules(false)} />}
            </AnimatePresence>

            {/* Global Overlays */}
            <AnimatePresence>
                {localGameState.status !== 'InProgress' && showGameOver && (
                    <motion.div 
                        initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
                        className="fixed inset-0 bg-slate-950/80 flex items-center justify-center p-5 sm:p-8 z-[200] backdrop-blur-sm text-center overflow-y-auto"
                    >
                        <motion.div 
                            initial={{ scale: 0.9, y: 50 }} animate={{ scale: 1, y: 0 }}
                            className="bg-slate-800/95 p-6 sm:p-12 rounded-[2rem] sm:rounded-[3rem] shadow-[0_0_100px_rgba(0,0,0,0.8)] border border-slate-700 w-full max-w-sm relative my-auto"
                        >
                            <button onClick={() => setShowGameOver(false)} className="t-micro absolute -top-3 -right-2 sm:-top-4 sm:-right-4 bg-slate-700 hover:bg-slate-600 text-white font-black px-4 sm:px-6 py-2 sm:py-2.5 rounded-full border border-slate-600 shadow-xl uppercase">View Board</button>
                            <div className="text-[clamp(3rem,16vw,5rem)] mb-4 sm:mb-8 animate-bounce leading-none">{localGameState.status === 'Won' ? '🏆' : '💀'}</div>
                            <h2 className="text-[clamp(2rem,10vw,3rem)] font-black mb-4 tracking-tighter italic uppercase text-transparent bg-clip-text bg-gradient-to-b from-white to-slate-400">
                                {localGameState.status === 'Won' ? 'Victory' : 'Defeated'}
                            </h2>
                            {typeof localGameState.status === 'object' && 'Lost' in localGameState.status && (
                                <p className="t-body text-slate-300 mb-6 sm:mb-10 font-bold bg-black/30 p-4 sm:p-5 rounded-2xl leading-relaxed border border-white/5">
                                    {localGameState.status.Lost}
                                </p>
                            )}
                            {replaySeed && gameId && (
                                <PlayOfTheGame
                                    key={replaySeed}
                                    gameId={gameId}
                                    seed={replaySeed}
                                    players={localGameState.players}
                                    onWatch={step => setReplay({ gameId, seed: replaySeed, step })}
                                />
                            )}
                            <button onClick={restartTable} className="t-label w-full bg-blue-600 hover:bg-blue-500 text-white font-black py-4 sm:py-6 rounded-[1.5rem] sm:rounded-[2rem] shadow-2xl transition-all active:scale-95 border-b-4 border-blue-800 uppercase tracking-widest mb-3 sm:mb-4">Play Again</button>
                            {isHost && (
                                <button onClick={() => setShowNewGame(true)} className="t-label w-full bg-amber-600 hover:bg-amber-500 text-white font-black py-4 sm:py-6 rounded-[1.5rem] sm:rounded-[2rem] shadow-2xl transition-all active:scale-95 border-b-4 border-amber-800 uppercase tracking-widest mb-3 sm:mb-4">New Game</button>
                            )}
                            {dailyDay && (
                                <button onClick={() => setDailyOpen(localGameState.players.length)} data-testid="daily-board-open" className="t-label w-full bg-amber-700 hover:bg-amber-600 text-white font-black py-3 sm:py-4 rounded-[1.5rem] sm:rounded-[2rem] shadow-2xl transition-all active:scale-95 border border-amber-500 uppercase tracking-widest mb-3 sm:mb-4">📅 Today's board</button>
                            )}
                            {replaySeed && gameId && (
                                <button onClick={() => setReplay({ gameId, seed: replaySeed })} data-testid="replay-open" className="t-label w-full bg-slate-800 hover:bg-slate-700 text-slate-200 font-black py-3 sm:py-4 rounded-[1.5rem] sm:rounded-[2rem] shadow-2xl transition-all active:scale-95 border border-slate-600 uppercase tracking-widest mb-3 sm:mb-4">▶ Watch replay</button>
                            )}
                            {!lab && <>
                            <button onClick={() => setShowLeaderboard(true)} data-testid="leaderboard-open" className="t-label w-full bg-slate-800 hover:bg-slate-700 text-amber-300 font-black py-3 sm:py-4 rounded-[1.5rem] sm:rounded-[2rem] shadow-2xl transition-all active:scale-95 border border-slate-600 uppercase tracking-widest mb-3 sm:mb-4">🏆 Leaderboard</button>
                            <button onClick={() => exitToMenu()} className="t-label w-full bg-slate-700 hover:bg-slate-600 text-white font-black py-4 sm:py-6 rounded-[1.5rem] sm:rounded-[2rem] shadow-2xl transition-all active:scale-95 border-b-4 border-slate-900 uppercase tracking-widest">Main Menu</button>
                            </>}
                        </motion.div>
                    </motion.div>
                )}
            </AnimatePresence>

            {/* After the game-over card in the DOM, so it opens on top of it. */}
            <AnimatePresence>
                {replay && <Replay key="replay" gameId={replay.gameId} seed={replay.seed} startAt={replay.step} onClose={() => setReplay(null)} />}
                {dailyOpen !== null && (
                    <DailyChallenge
                        key="daily"
                        initialPlayerCount={dailyOpen}
                        onClose={() => setDailyOpen(null)}
                        onPlay={(n) => { setDailyOpen(null); exitToMenu(); void createGame(n, true); }}
                    />
                )}
            </AnimatePresence>
            <AnimatePresence>
                {showLeaderboard && (
                    <Leaderboard initialPlayerCount={localGameState.players.length} onClose={() => setShowLeaderboard(false)} />
                )}
            </AnimatePresence>

            {/* New Game player-count modal (available mid-game and from Game Over) */}
            <AnimatePresence>
                {showNewGame && (
                    <motion.div 
                        initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
                        className="fixed inset-0 bg-slate-950/80 flex items-center justify-center p-8 z-[210] backdrop-blur-sm text-center"
                    >
                        <motion.div 
                            initial={{ scale: 0.9, y: 50 }} animate={{ scale: 1, y: 0 }}
                            className="bg-slate-800/95 p-12 rounded-[3rem] shadow-[0_0_100px_rgba(0,0,0,0.8)] border border-slate-700 w-full max-w-sm relative"
                        >
                            <button onClick={() => setShowNewGame(false)} className="absolute -top-4 -right-4 bg-slate-700 hover:bg-slate-600 text-white t-micro font-black px-6 py-2.5 rounded-full border border-slate-600 shadow-xl uppercase">Close</button>
                            <h2 className="text-3xl font-black mb-2 tracking-tighter italic uppercase text-transparent bg-clip-text bg-gradient-to-b from-amber-300 to-amber-600">New Game</h2>
                            <p className="text-slate-400 text-xs font-bold mb-8 leading-relaxed">Deal a fresh game in this room. Everyone keeps their seats; extra members watch.</p>
                            <div className="grid grid-cols-2 gap-4">
                                {[1, 2, 3, 4].map(n => (
                                    <button key={n} onClick={() => { setShowNewGame(false); startNewGame(n); }} data-testid={`new-game-${n}`} className="bg-blue-600 hover:bg-blue-500 text-white font-black py-6 rounded-2xl shadow-lg active:scale-95 transition-all text-lg">
                                        {n} Player{n > 1 ? 's' : ''}
                                    </button>
                                ))}
                            </div>
                            <p className="text-slate-500 t-micro font-black uppercase tracking-widest mt-8">Room ID: {gameId}</p>
                        </motion.div>
                    </motion.div>
                )}
            </AnimatePresence>

            {localGameState.status !== 'InProgress' && !showGameOver && (
                <motion.button 
                    initial={{ y: 100 }} animate={{ y: 0 }}
                    onClick={() => setShowGameOver(true)} 
                    className="t-label fixed left-1/2 -translate-x-1/2 bg-blue-600 hover:bg-blue-500 text-white font-black px-8 sm:px-10 py-4 sm:py-5 rounded-full shadow-2xl z-[110] border-b-4 border-blue-800 uppercase tracking-widest animate-pulse"
                    style={{ bottom: 'calc(var(--safe-b) + 3rem)' }}
                >
                    Show Result
                </motion.button>
            )}
        </div>

            {/* Docked panels share the column's height, log above chat so the
                chat box sits at the bottom where a composer usually is. */}
            {docked && (showLog || showChat) && (
                <aside data-testid="side-panels" className="w-80 flex-shrink-0 h-full flex flex-col gap-2 p-2 pl-0">
                    <AnimatePresence>{showLog && logPanel}</AnimatePresence>
                    <AnimatePresence>{showChat && chatPanel}</AnimatePresence>
                </aside>
            )}
        </div>
    );
};

export default App;
