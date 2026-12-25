// rules: suspendFailToFailSync
import { Effect } from "effect"
declare const why: () => string
export const fail = Effect.suspend(() => Effect.fail(why()))
export const die = Effect.suspend(() => Effect.die(why()))
