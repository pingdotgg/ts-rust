// rules: matchToResultOrOption
import { Effect, Option, Result, pipe } from "effect"
declare const ping: Effect.Effect<number, string>
export const a = Effect.match(ping, { onFailure: Result.fail, onSuccess: Result.succeed })
export const b = ping.pipe(Effect.match({ onSuccess: (ms) => pipe(ms, Result.succeed), onFailure: (reason) => Result.fail(reason) }))
export const c = ping.pipe(Effect.match({ onFailure: () => Option.none<number>(), onSuccess: Option.some }))
export const d = Effect.match(ping, { onFailure: Option.none, onSuccess: (ms) => Option.some(ms) })
export const e = Effect.matchEffect(ping, {
  onFailure: (reason) => Effect.succeed(Result.fail(reason)),
  onSuccess: (ms) => Result.succeed(ms).pipe(Effect.succeed),
})
export const f = ping.pipe(Effect.map(Option.some), Effect.catch((_) => pipe(Option.none(), Effect.succeed)))
export const g = ping.pipe(
  Effect.map((ms) => Result.succeed(ms)),
  Effect.catch((reason) => Effect.succeed(Result.fail(reason))),
  Effect.match({ onFailure: Result.fail, onSuccess: Result.succeed }),
)
// The other way around, or two containers.
export const h = Effect.match(ping, { onFailure: Result.succeed, onSuccess: Result.fail })
export const i = Effect.match(ping, { onFailure: () => Option.none(), onSuccess: Result.succeed })
export const j = Effect.match(ping, { onFailure: Result.succeed, onSuccess: Result.succeed })
// The handlers do more.
export const k = Effect.match(ping, { onFailure: (reason) => Result.fail(reason.length), onSuccess: Result.succeed })
export const l = Effect.match(ping, { onFailure: Result.fail, onSuccess: (ms) => Result.succeed<number>(ms) })
export const m = Effect.match(ping, { onFailure: Result.fail, onSuccess: Result.succeed, ...{} })
export const n = Effect.matchEffect(ping, { onFailure: () => Effect.succeed(Option.none()), onSuccess: (ms) => Effect.succeed(ms) })
export const o = Effect.matchEffect(ping, { onFailure: () => Effect.succeedNone, onSuccess: Effect.succeedSome })
export const p = ping.pipe(Effect.map(Option.some), Effect.asVoid, Effect.catch(() => Effect.succeed(Option.none())))
export const q = ping.pipe(Effect.map(Option.some), Effect.catch(() => Effect.succeedNone))
export const r = ping.pipe(Effect.map(Option.some), Effect.catch(() => Effect.succeed<Option.Option<number>>(Option.none())))
