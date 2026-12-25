// rules: matchBooleanToIsSuccess
import { Effect, Option } from "effect"
declare const ping: Effect.Effect<number, string>
declare const rest: { readonly onSuccess?: () => boolean }
export const a = Effect.match(ping, { onFailure: () => false, onSuccess: () => true })
export const b = ping.pipe(Effect.match({ onSuccess: (_) => (false), "onFailure": function (_) { return true } }))
export const c = Effect.matchEager({ onFailure: () => false, onSuccess: () => true })(ping)
export const d = Effect.match(ping, { onFailure: () => { return true }, onSuccess: () => false } as const)
export const e = Effect.match(ping, { ...{}, onFailure: () => false, onSuccess: (): boolean => true })
// The value counts, or it is always the same.
export const f = Effect.match(ping, { onFailure: () => false, onSuccess: (ms) => ms < 100 })
export const g = Effect.match(ping, { onFailure: () => true, onSuccess: () => true })
export const h = Effect.match(ping, { onFailure: () => false, onSuccess: () => !false })
export const i = Effect.match(ping, { onFailure: () => false, onSuccess: ({}) => true })
export const j = Effect.match(ping, { onFailure() { return false }, onSuccess: () => true })
export const k = Effect.match(ping, { onFailure: () => false, onSuccess: () => true, ...rest })
export const l = Effect.matchCause(ping, { onFailure: () => false, onSuccess: () => true })
export const m = Option.match(Option.some(1), { onNone: () => false, onSome: () => true })
