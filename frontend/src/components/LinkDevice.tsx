/**
 * LinkDevice.tsx - puts this player's profile on another device, with no
 * passwords: one device shows a one-time code, the other types it in. After
 * that both are the same player, with the same seats and leaderboard record.
 *
 * Calls `POST /api/profile/link-code` and `POST /api/profile/link` through
 * api.ts; shows loading, error and done states for each (Standards 16.4).
 *
 * Changes:
 * - 2026-11-29: Created.
 */
import React, { useState } from 'react';
import Modal from './Modal';
import { NO_AUTOFILL } from '../noAutofill';
import { apiPostJson, readApiErrorMessage, unreachableMessage } from '../api';

interface LinkDeviceProps {
    onClose: () => void;
    /** This device now plays as `name`: the menu takes it as its saved name,
     *  or the next join would rename the profile to this device's old name. */
    onLinked: (name: string) => void;
}

type Step<T> = { state: 'idle' } | { state: 'busy' } | { state: 'error'; message: string } | { state: 'done'; value: T };

/** POSTs and reads the JSON answer, or a message saying why not. */
const post = async <T,>(path: string, body: unknown, fallback: string): Promise<Step<T>> => {
    try {
        const res = await apiPostJson(path, body);
        if (!res.ok) return { state: 'error', message: await readApiErrorMessage(res, fallback) };
        return { state: 'done', value: (await res.json()) as T };
    } catch (error) {
        return { state: 'error', message: unreachableMessage(error) };
    }
};

const LinkDevice: React.FC<LinkDeviceProps> = ({ onClose, onLinked }) => {
    const [shown, setShown] = useState<Step<{ code: string; expires_in_minutes: number }>>({ state: 'idle' });
    const [typed, setTyped] = useState('');
    const [linked, setLinked] = useState<Step<{ name: string }>>({ state: 'idle' });

    const showCode = async () => {
        setShown({ state: 'busy' });
        setShown(await post('/api/profile/link-code', {}, 'Could not make a code. Please try again.'));
    };

    const useCode = async (e: React.FormEvent) => {
        e.preventDefault();
        if (!typed.trim()) return;
        setLinked({ state: 'busy' });
        const result = await post<{ name: string }>('/api/profile/link', { code: typed }, 'That code did not work.');
        setLinked(result);
        if (result.state === 'done') onLinked(result.value.name);
    };

    return (
        <Modal title="Link a device" onClose={onClose} testId="link-device">
            <p className="t-label text-slate-400">
                Play as the same player on your phone and your computer: same seats, same leaderboard record. No password needed.
            </p>

            <section className="flex flex-col gap-2 bg-slate-800/60 rounded-2xl p-3">
                <h3 className="t-micro font-black uppercase tracking-widest text-slate-400">On the device you already play on</h3>
                {shown.state === 'done' ? (
                    <div className="text-center">
                        <div data-testid="link-code" className="font-mono font-black text-3xl tracking-[0.2em] text-amber-300 select-all">
                            {shown.value.code}
                        </div>
                        <p className="t-micro text-slate-400 mt-1">
                            Type this on the other device within {shown.value.expires_in_minutes} minutes. It works once.
                        </p>
                    </div>
                ) : (
                    <button
                        onClick={showCode}
                        disabled={shown.state === 'busy'}
                        className="t-label bg-blue-600 hover:bg-blue-500 disabled:opacity-40 font-black py-2.5 rounded-xl uppercase tracking-widest"
                    >
                        {shown.state === 'busy' ? 'Making a code…' : 'Show a code'}
                    </button>
                )}
                {shown.state === 'error' && <p role="alert" className="t-label text-red-300">{shown.message}</p>}
            </section>

            <section className="flex flex-col gap-2 bg-slate-800/60 rounded-2xl p-3">
                <h3 className="t-micro font-black uppercase tracking-widest text-slate-400">On the new device</h3>
                {linked.state === 'done' ? (
                    <p data-testid="link-done" className="t-label text-green-300 font-black">
                        Done - this device now plays as {linked.value.name}.
                    </p>
                ) : (
                    <form onSubmit={useCode} className="flex gap-2">
                        <input
                            type="text"
                            {...NO_AUTOFILL}
                            aria-label="Link code"
                            placeholder="ABCD-EFGH"
                            value={typed}
                            onChange={(e) => setTyped(e.target.value)}
                            maxLength={12}
                            className="flex-1 min-w-0 bg-slate-900 border border-slate-700 rounded-xl px-3 py-2 font-mono uppercase text-center focus:ring-2 focus:ring-blue-500 outline-none"
                        />
                        <button
                            type="submit"
                            disabled={!typed.trim() || linked.state === 'busy'}
                            className="t-label bg-blue-600 hover:bg-blue-500 disabled:opacity-40 font-black px-4 rounded-xl uppercase"
                        >
                            Link
                        </button>
                    </form>
                )}
                {linked.state === 'error' && <p role="alert" className="t-label text-red-300">{linked.message}</p>}
            </section>
        </Modal>
    );
};

export default LinkDevice;
