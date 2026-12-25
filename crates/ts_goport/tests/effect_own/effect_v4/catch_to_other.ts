// rules: catchAllToMapError, catchToOrElseSucceed
import { Effect, pipe } from "effect"
import { catch as recover } from "effect/Effect"
declare const task: Effect.Effect<number, string>
const again = Effect.catch
const Module = Effect
export const a = task.pipe(Effect.catch((error) => Effect.fail({ error })))
export const b = task.pipe(recover((error) => Effect.fail({ error })))
export const c = task.pipe(again(() => Effect.succeed(0)))
export const d = Effect.catch(task, () => Effect.succeed(0))
export const e = Effect["catch"](task, () => Effect.fail(0))
export const f = task.pipe(Effect.catch(() => { return Effect.succeed(0) }))
export const g = task.pipe(Effect.catch(function () { return Effect.fail(0) }))
export const h = task.pipe(Effect.catch((error) => Effect.succeed(error)))
export const i = pipe(task, Module.catch(() => (Effect.succeed(0))))
export const j = task.pipe(Effect.catch(() => Effect.void))
export const k = Effect.fn("k")(function* () { return yield* task }, Effect.catch(() => Effect.succeed(0)))
export const l = task.pipe(Effect.catchCause(() => Effect.succeed(0)))
