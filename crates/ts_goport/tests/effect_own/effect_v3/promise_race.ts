// rules: promiseRaceInEffect
import { Effect } from "effect"
declare const list: Array<Promise<number>>
export const race = Effect.promise(() => Promise.race(list))
export const any = Effect.promise(() => Promise.any(list))
