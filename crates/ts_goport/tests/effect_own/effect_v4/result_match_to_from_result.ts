// rules: resultMatchToFromResult
import { Effect, Result, pipe } from "effect"
declare const port: Result.Result<number, string>
declare const both: Result.Result<number, string> & { readonly success: number; readonly failure: string }
declare const other: Result.Result<number, string>
export const a = Result.match(port, { onFailure: Effect.fail, onSuccess: Effect.succeed })
export const b = port.pipe(Result.match(({ "onSuccess": (value) => pipe(value, Effect.succeed), onFailure: (reason) => Effect.fail(reason) })))
export const c = Result.isSuccess(port) ? Effect.succeed(port.success) : Effect.fail(port.failure)
export const d = pipe(both, Result.isFailure) ? pipe((both).failure, Effect.fail) : (Effect.succeed(both.success))
// The value changes, or it is of another result.
export const e = Result.match(port, { onFailure: Effect.fail, onSuccess: (value) => Effect.succeed(value + 1) })
export const f = Result.match(port, { onFailure: Effect.die, onSuccess: Effect.succeed })
export const g = Result.isSuccess(port) && Result.isFailure(other) ? Effect.succeed(port.success) : Effect.fail("no")
export const h = Result.isSuccess(port) ? Effect.succeed(port.success) : Effect.fail("no")
export const i = Result.isFailure(port) && Result.isSuccess(other) ? Effect.fail(port.failure) : Effect.succeed(1)
export const j = Result.isFailure(other) ? Effect.fail(other.failure) : Result.isSuccess(port) ? Effect.succeed(other.success) : Effect.void
// Not the shape of a condition, or more types.
export const k = (Result.isSuccess(port)) ? Effect.succeed(port.success) : Effect.fail(port.failure)
export const l = !Result.isSuccess(port) ? Effect.fail(port.failure) : Effect.succeed(port.success)
export const m = Result.isSuccess(port) ? Effect.succeed<number>(port.success) : Effect.fail(port.failure)
export const n = Result.match(port, { onFailure: (reason) => Effect.fail<string>(reason), onSuccess: Effect.succeed })
export const o = Result.match(port, { ...{}, onFailure: Effect.fail, onSuccess: Effect.succeed })
