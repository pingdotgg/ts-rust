// rules: effectTryWithoutCatch
import { Effect } from "effect"
export const text = Effect.try(() => "")
export const promise = Effect.tryPromise(async () => "")
