// rules: runOfExitToRunExit
import { Context, Effect, pipe } from "effect"
import { runPromise } from "effect/Effect"
const task = Effect.succeed(1)
const run = Effect.runPromise
const context = Context.empty()
export const a = Effect.runPromise(Effect.exit(task))
export const b = task.pipe(Effect.exit, Effect.runPromise)
export const c = pipe(task, Effect.exit, runPromise)
export const d = run(task.pipe(Effect.asVoid, Effect.exit))
export const e = Effect.runPromiseWith(context)(Effect.exit(task))
export const f = pipe(task, Effect.exit, Effect.runPromiseWith(context))
export const g = Effect.runPromise(Effect.exit(task), {})
export const h = Effect.runPromise(Effect.exit(task).pipe(Effect.asVoid))
export const i = Effect.runPromise(task)
export const j = Effect.runSync(Effect.exit(task))
export const k = Effect.runPromise(pipe(Effect.runPromise(Effect.exit(task)), () => Effect.exit(task)))
