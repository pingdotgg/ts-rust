// rules: flatMapMapToZipWith
import { Effect, pipe } from "effect"
declare const user: Effect.Effect<{ readonly name: string }>
declare const place: Effect.Effect<{ readonly city: string }, "nowhere">
declare const near: (name: string) => Effect.Effect<string>
export const a = Effect.flatMap(user, (u) => Effect.map(place, (p) => `${u.name} in ${p.city}`))
export const b = user.pipe(Effect.flatMap(({ name }) => { return (pipe(place, Effect.asVoid, Effect.map(() => ({ name })))) }))
export const c = user.pipe(Effect.flatMap(<A extends { readonly name: string }>(u: A) => place.pipe(Effect.map(({ city }) => [u, city]))))
export const d = pipe(user, Effect.flatMap(function (u) { return Effect.map(place, function (p) { return [u, p] }) }))
// The inner effect needs the outer value, or nothing does.
export const e = Effect.flatMap(user, (u) => Effect.map(near(u.name), (city) => [u, city]))
export const f = Effect.flatMap(user, ({ name }) => Effect.map(near(name), (city) => [name, city]))
export const g = Effect.flatMap(user, (u) => Effect.map(place, (p) => p.city))
export const h = Effect.flatMap(user, () => Effect.map(place, (p) => p.city))
export const i = Effect.flatMap(user, ({}) => Effect.map(place, (p) => p.city))
export const j = Effect.flatMap(user, <A>(u: A) => Effect.map(place as Effect.Effect<A>, (p) => [u, p]))
// Only the outer value comes out, or a default value runs before.
export const k = Effect.flatMap(user, (u) => Effect.map(place, () => u))
export const l = Effect.flatMap(user, (u) => Effect.map(place, (p = { city: u.name }) => [u, p]))
export const m = Effect.flatMap(user, (u) => Effect.map(place, (u) => u))
// The callback gives more than its parameter.
export const n = user.pipe(Effect.flatMap(function self(u) { return Effect.map(place, () => [self, u]) }))
export const o = user.pipe(Effect.flatMap(function (u) { return Effect.map(place, () => [arguments, u]) }))
export const p = user.pipe(Effect.flatMap((u) => { const x = u; return Effect.map(place, () => [x]) }))
export const q = user.pipe(Effect.flatMap((u) => Effect.map(place, (p) => [u, p]).pipe(Effect.asVoid)))
