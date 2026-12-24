import type { GameState } from './types'

export const puzzles = [
  ['precision', 'Spades reduce both Kings’ attacks. Kill each King exactly.', 18, 33, 65, 99],
  ['carry', 'Spades still reduce attack after the next King takes over.', 24, 117, 151, 182, 202],
  ['standard', 'Normal combat rules.', 34, 181, 14, 127],
  ['exact', 'Kill both Kings exactly.', 201, 279, 118, 0],
  ['alternate', 'Consecutive attacks on one King cannot share a suit.', 207, 48, 112, 239],
] as const
export const choices = puzzles.flatMap(([rule, text, ...seeds]) =>
  seeds.map(seed => ({ id: rule + '-' + seed, text, rule, seed })))
export const lab = import.meta.env.MODE === 'lab'
  ? choices.find(c => c.id === new URLSearchParams(location.search).get('lab')) ?? choices[0]
  : null

export async function labState(path: string): Promise<GameState> {
  const response = await fetch('/lab-state?rule=' + lab!.rule + '&seed=' + lab!.seed + '&path=' + path)
  if (!response.ok) throw Error('Local puzzle engine unavailable')
  const result = await response.json()
  if (result.Err) throw Error(result.Err)
  return result.Ok
}
