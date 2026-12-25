// rules: effectSucceedWithVoid, effectSucceedWithUndefined
import { Effect, pipe } from "effect"
export const a = Effect.succeed(undefined)
export const b: Effect.Effect<void> = Effect.succeed(undefined)
export const c = Effect.succeed((void 0)).pipe(Effect.as(1))
export const d = pipe(undefined, Effect.succeed, Effect.asVoid)
export const e = Effect.succeed<number | undefined>(undefined)
export const f = (Effect.succeed)(undefined)
export const g = (undefined: string) => Effect.succeed(undefined)
export const h = Effect.succeed(void 1)
export const i = Effect.asVoid(Effect.succeed(null))
export const j = Effect.succeed<void>(undefined)
export const k = pipe(void 0 as void, Effect.succeed)
