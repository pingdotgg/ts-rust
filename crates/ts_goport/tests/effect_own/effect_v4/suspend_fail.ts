// rules: suspendFailToFailSync
import { Effect, pipe } from "effect"
import { fail, suspend } from "effect/Effect"
declare const why: () => string
declare const ready: () => boolean
export const direct = Effect.suspend(() => Effect.fail(why()))
export const block = Effect.suspend(function () {
  return (pipe(Effect.fail<string>(why())))
}).pipe(Effect.withSpan("block"))
export const steps = pipe(() => fail(1), suspend, Effect.exit)
// None of these is one `fail`, or its type can be another one.
export const die = Effect.suspend(() => Effect.die(why()))
export const typed = Effect.suspend((): Effect.Effect<never, unknown> => Effect.fail(why()))
export const typeArguments = Effect.suspend<never, string | number, never>(() => Effect.fail(why()))
export const either = Effect.suspend(() => (ready() ? Effect.fail(1) : Effect.fail(2)))
export const two = Effect.suspend(() => {
  const text = why()
  return Effect.fail(text)
})
export const after = Effect.suspend(() => Effect.fail(why()).pipe(Effect.orDie))
