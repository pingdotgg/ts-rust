// rules: effectInFailure
import { Effect } from "effect"
const inner = Effect.void
export const failed = Effect.fail(inner)
export const wrapped = (Effect.fail(inner))
export const checked = Effect.fail(inner) satisfies Effect.Effect<never, unknown>
declare const service: { readonly run: Effect.Effect<number, Effect.Effect<string> | "a"> }
export const viaAccess = service.run
export const literal = { inner: service.run, viaAccess }
export const flipped = service.run.pipe(Effect.flip)
