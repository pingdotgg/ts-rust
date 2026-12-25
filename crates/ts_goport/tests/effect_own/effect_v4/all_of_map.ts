// rules: allOfMapToForEach
import { Array as Arr, Effect, pipe } from "effect"
const xs: ReadonlyArray<number> = [1, 2]
const all = Effect.all
const f = (n: number) => Effect.succeed(n)
export const a = Effect.all(xs.map(f))
export const b = Effect.all((xs.map(f)), { concurrency: 2 })
export const c = Effect.all(xs.map(f), { mode: "result" })
export const d = pipe(xs.map(f), Effect.all)
export const g = all([...xs].map(f), { discard: true })
export const i = pipe(xs, Arr.map(f), Effect.all)
export const j = Effect.all(xs.map((n) => n).map(f)).pipe(Effect.map(() => Effect.all([3].map(f))))
export const k = Effect.all([1, 2].map((n) => Effect.all([n].map(f))))
export const l = Effect.all(Arr.map(xs, f))
export const m = Effect.all({ map: () => [f(1)] }.map())
export const n = pipe(xs.map(f), Effect.all, Effect.map((ns) => ns.map(f)), Effect.flatMap(Effect.all))
export const o = Effect.all(new Set([1]).values().map(f))
