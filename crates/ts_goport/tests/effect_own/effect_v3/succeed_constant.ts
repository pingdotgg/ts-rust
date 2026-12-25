// rules: effectSucceedWithVoid, effectSucceedWithUndefined
import { Effect } from "effect"
export const a = Effect.succeed(undefined)
export const b: Effect.Effect<void> = Effect.succeed(void 0)
