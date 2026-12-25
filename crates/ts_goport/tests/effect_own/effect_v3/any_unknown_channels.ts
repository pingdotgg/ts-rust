// rules: anyUnknownInErrorContext, effectInFailure
import { Effect } from "effect"
declare const service: { readonly run: Effect.Effect<number, any, unknown> }
export const viaAccess = service.run
export const wrapped = (Effect.orDie(service.run))
export const failed = Effect.fail(Effect.succeed(1))
export const again = (failed)
