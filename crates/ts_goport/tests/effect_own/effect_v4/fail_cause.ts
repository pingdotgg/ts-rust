// rules: failCauseToConstructor
import { Cause, Effect, pipe } from "effect"
const { failCauseSync } = Effect
declare const why: () => string
declare const cause: Cause.Cause<string>
export const direct = Effect.failCause(Cause.fail(why()))
export const steps = pipe(why(), (text) => text.length, Cause.die, Effect.failCause)
export const inFn = Effect.fn(function* () {
  return yield* Effect.sync(why)
}, Effect.flatMap((text) => Effect.failCause(Cause.fail(text))))
export const lazy = failCauseSync(() => pipe(why(), Cause.fail))
export const asStep = pipe(() => Cause.fail(1), Effect.failCauseSync, Effect.exit)
// None of these is one failure, or its type can be another one.
export const lazyDie = Effect.failCauseSync(() => Cause.die(why()))
export const both = Effect.failCause(Cause.combine(Cause.fail(1), Cause.die(2)))
export const known = Effect.failCause(cause)
export const typeArguments = Effect.failCause<unknown>(Cause.fail(why()))
export const typed = Effect.failCauseSync((): Cause.Cause<unknown> => Cause.fail(why()))
