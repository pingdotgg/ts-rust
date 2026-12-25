// rules: failCauseToConstructor
import { Cause, Effect } from "effect"
declare const why: () => string
export const fail = Effect.failCauseSync(() => Cause.fail(why()))
export const die = Effect.failCauseSync(() => Cause.die(why()))
export const now = Effect.failCause(Cause.die(why()))
