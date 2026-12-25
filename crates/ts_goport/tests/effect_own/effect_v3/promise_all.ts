// rules: promiseAllInEffect
import { Effect } from "effect"
declare const list: Array<Promise<number>>
export const settled = Effect.promise(() => Promise.allSettled(list))
