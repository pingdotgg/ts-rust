// rules: mapConstToAs
import { Effect, pipe } from "effect"
declare const save: Effect.Effect<number>
declare const other: string
enum State { Ready = 1 }
const done = { state: "done" }
let next = 1
export const a = save.pipe(Effect.map(() => "saved"))
export const b = Effect.map(save, (_) => -1)
export const c = pipe(save, Effect.map(function (_: number) { return (done) }), Effect.asVoid)
export const d = Effect.map((size: number) => State.Ready)(save)
export const e = save.pipe(Effect.map(() => other), Effect.map(() => null))
export const f = Effect.fn("f")(function* () { return yield* save }, Effect.map(() => true))
// Not a constant, or not there yet.
export const g = save.pipe(Effect.map(() => next), Effect.map(() => later), Effect.map(() => `${done.state}`))
export const h = save.pipe(Effect.map(() => ({ state: "done" })), Effect.map(() => +1))
const later = 2
// `Effect.asVoid` is for these.
export const i = save.pipe(Effect.map(() => undefined), Effect.map(() => void 0))
// The callback says more than its value.
export const j = save.pipe(Effect.map((): number => 1), Effect.map<number, 1>(() => 1), Effect.map(() => "a" as const))
export const k = save.pipe(Effect.map((_ = 1) => 1), Effect.map((..._) => 1), Effect.map(({}) => 1))
export const l = save.pipe(Effect.map(function (this: void) { return 1 }), Effect.map(<A>() => 1))
