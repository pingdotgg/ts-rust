// rules: globalJsonInEffect
import { Effect } from "effect"
export const text = Effect.sync(() => JSON.stringify(1))
