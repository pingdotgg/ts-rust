// rules: flatMapIdentityToFlatten
import { Effect, Function as F, Option, identity, pipe } from "effect"
type Inner = Effect.Effect<string, Error>
declare const nested: Effect.Effect<Inner, number>
export const a = nested.pipe(Effect.flatMap((inner) => inner))
export const b = Effect.flatMap(nested, function (inner) { return (inner) })
export const c = pipe(nested, Effect.flatMap(identity))
export const d = Effect.flatMap(nested, F.identity)
export const e = Effect.succeed(nested).pipe(Effect.flatMap((x) => x), Effect.flatMap((x) => x))
declare const either: Effect.Effect<Effect.Effect<string> | Effect.Effect<string, Error>>
export const f = either.pipe(Effect.flatMap((inner) => inner))
// A name for `identity`, or a function that says more than its parameter.
const same = identity
export const g = Effect.flatMap(Effect.flatMap(Effect.succeed(nested), same), identity<Inner>)
export const h = nested.pipe(Effect.flatMap((inner: Inner) => inner))
export const i = nested.pipe(Effect.flatMap((inner): Inner => inner))
export const j = nested.pipe(Effect.flatMap((inner?) => inner!))
export const k = nested.pipe(Effect.flatMap(<A>(inner: A) => inner))
export const l = nested.pipe(Effect.flatMap((inner) => { const x = inner; return x }))
export const m = nested.pipe(Effect.flatMap<Inner, string, Error, never>((inner) => inner))
// Nothing to flatten.
declare const any: Effect.Effect<any>
export const n = any.pipe(Effect.flatMap((inner) => inner))
export const o = Effect.fail("no").pipe(Effect.flatMap((inner) => inner))
export const p = Effect?.flatMap(nested, (inner) => inner)
export const q = nested.pipe(Effect.andThen((inner) => inner))
export const r = Option.flatMap(Option.some(Option.some(1)), (inner) => inner)
