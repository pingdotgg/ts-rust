// rules: catchAllToMapError, catchToOrElseSucceed
import { Effect } from "effect"
import { catchAll } from "effect/Effect"
declare const task: Effect.Effect<number, string>
export const a = task.pipe(catchAll((error) => Effect.fail({ error })))
export const b = Effect.catchAll(task, () => Effect.succeed(0))
