// rules: lazyPromiseInEffectSync
import { Effect, pipe } from "effect"
const wait = async () => 1
declare const either: (() => Promise<number>) | (() => number)
declare const makes: () => () => Promise<number>
const start = Effect.sync
export const a = Effect.sync(() => Promise.resolve(1))
export const b = Effect.sync(wait)
export const c = pipe(wait, Effect.sync)
export const d = pipe(1, () => wait, Effect.sync)
export const e = pipe(wait, Effect.sync, Effect.asVoid)
export const f = start(wait)
export const g = Effect.sync(either)
export const h = Effect.sync(makes)
export const i = Effect.sync(makes())
export const j = Effect.promise(wait)
export const k = Effect.sync(() => { void wait() })
export const l = Effect.sync(((wait)))
export const m = [wait].map(Effect.sync)
