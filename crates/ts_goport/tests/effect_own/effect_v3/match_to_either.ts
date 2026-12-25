// rules: matchToResultOrOption
import { Effect, Either, Option } from "effect"
declare const ping: Effect.Effect<number, string>
export const a = Effect.match(ping, { onFailure: Either.left, onSuccess: Either.right })
export const b = ping.pipe(Effect.map((ms) => Either.right(ms)), Effect.catchAll((reason) => Effect.succeed(Either.left(reason))))
export const c = ping.pipe(Effect.map(Option.some), Effect.catchAll(() => Effect.succeed(Option.none())))
export const d = Effect.match(ping, { onFailure: Either.right, onSuccess: Either.left })
