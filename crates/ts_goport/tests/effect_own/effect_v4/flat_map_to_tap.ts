// rules: flatMapToTap
import { Effect, pipe } from "effect"
interface User { readonly name: string }
declare const find: Effect.Effect<User, "missing">
declare const audit: (user: User) => Effect.Effect<void, "offline">
declare const unknown: Effect.Effect<unknown>
export const a = find.pipe(Effect.flatMap((user) => audit(user).pipe(Effect.as(user))))
export const b = Effect.andThen(find, (user) => Effect.as(audit(user), (user)))
export const c = Effect.flatMap((value) => Effect.as(Effect.void, value))(unknown)
export const d = Effect.andThen((value) => pipe(Effect.void, Effect.as(value)))(unknown)
export const e = pipe(find, Effect.flatMap((user: User) => {
  const seen = (() => { return user })()
  return audit(seen).pipe(Effect.asVoid, Effect.map((_) => user))
}))
export const f = Effect.fn(function* () { return yield* find }, Effect.flatMap((user) => Effect.as(audit(user), user)))
// Another value comes out.
export const g = find.pipe(Effect.flatMap((user) => audit(user).pipe(Effect.as(user.name))))
export const h = find.pipe(Effect.flatMap((user) => audit(user).pipe(Effect.map((user) => user))))
export const i = find.pipe(Effect.flatMap((user) => { user = { name: "b" }; return Effect.as(audit(user), user) }))
export const j = find.pipe(Effect.flatMap((user) => {
  if (user.name === "a") return Effect.succeed(user)
  return Effect.as(audit(user), user)
}))
declare const wide: Effect.Effect<User & { readonly age: number }>
export const k = wide.pipe(Effect.flatMap((user: User) => Effect.as(audit(user), user)))
// The callback says more, or it runs nothing.
export const l = find.pipe(Effect.flatMap((user): Effect.Effect<User, "offline"> => Effect.as(audit(user), user)))
export const m = Effect.flatMap((user: User) => Effect.as(audit(user), user))(find)
export const n = find.pipe(Effect.flatMap(({ name }) => Effect.as(audit({ name }), name)))
export const o = find.pipe(Effect.flatMap((user) => Effect.succeed(user)))
export const p = find.pipe(Effect.andThen((user) => audit(user).pipe(Effect.map(({}) => user))))
export const q = find.pipe(Effect.tap((user) => audit(user).pipe(Effect.as(user))))
