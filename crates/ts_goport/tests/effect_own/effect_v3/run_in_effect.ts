// rules: runEffectInsideEffect
import { Effect, pipe } from "effect"
const task = Effect.succeed(1)
export const gen = Effect.gen(function* () {
  yield* task
  pipe(task, Effect.runSyncExit)
  return () => Effect.runPromiseExit(task)
})
