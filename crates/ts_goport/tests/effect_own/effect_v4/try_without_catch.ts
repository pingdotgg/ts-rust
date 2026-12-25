// rules: effectTryWithoutCatch
import { Effect, pipe } from "effect"
declare const read: () => string
declare const ask: (signal: AbortSignal) => Promise<string>
declare const unknown: any
class ReadFailed {
  readonly _tag = "ReadFailed"
}
export const short = Effect.try(() => read())
export const named = Effect.tryPromise(ask).pipe(Effect.retry({ times: 2 }))
export const steps = pipe(ask, (f) => Effect.tryPromise(f), Effect.exit)
export const inGen = Effect.gen(function* () {
  return yield* Effect.tryPromise(async () => 1)
})
export const full = Effect.try({ try: read, catch: () => new ReadFailed() })
export const fullPromise = Effect.tryPromise({ try: ask, catch: () => new ReadFailed() })
export const any = Effect.try(unknown)
export const own = { try: (f: () => string) => f() }.try(read)
