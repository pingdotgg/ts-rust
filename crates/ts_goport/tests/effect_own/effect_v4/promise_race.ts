// rules: promiseRaceInEffect
import { Effect, pipe } from "effect"
type Work = Promise<number>
declare const list: ReadonlyArray<Work>
declare const pair: [Work, Work]
declare const some: [Work, ...Array<Work>]
declare const listOrSome: Array<Work> | typeof some
declare const listOrPair: Array<Work> | typeof pair
declare const iterable: Iterable<Work>
const { any } = Promise
export const outside = () => Promise.race(list)
export const inside = Effect.gen(function* () {
  yield* Effect.promise(() => Promise.race(list))
  yield* Effect.promise(() => Promise["any"](some))
  yield* Effect.promise(() => Promise.any(listOrSome))
  yield* Effect.promise(() => pipe(list, (l) => Promise.any(l)))
  yield* Effect.promise(() => any.call(Promise, list))
  yield* Effect.promise(() => Promise.race(pair))
  yield* Effect.promise(() => Promise.race([list[0], list[1]]))
  yield* Effect.promise(() => Promise.race(listOrPair))
  yield* Effect.promise(() => Promise.race(iterable))
  yield* Effect.promise(() => Promise.race(new Set(list)))
  yield* Effect.promise(() => Promise.all(list))
})
export const generic = <T extends Array<Work>, U extends T | typeof pair, V extends Work>(t: T, u: U, v: Array<V>) =>
  Effect.tryPromise(async () => {
    await Promise.race(t)
    await Promise.race(u)
    await Promise.any(v)
  })
export const own = Effect.gen(function* () {
  const Promise = { race: (promises: unknown) => promises }
  return Promise.race(list)
})
