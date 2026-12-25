// rules: promiseAllInEffect
import { Effect, pipe } from "effect"
declare const list: ReadonlyArray<Promise<number>>
declare const pair: [Promise<number>, Promise<string>]
declare const some: [Promise<number>, ...Array<Promise<number>>]
export const outside = () => Promise.all(list)
export const inside = Effect.gen(function* () {
  yield* Effect.promise(() => Promise.all(list))
  yield* Effect.promise(() => Promise["all"](some))
  yield* Effect.promise(() => pipe(list, (l) => Promise.allSettled(l)))
  yield* Effect.promise(() => Promise.all(pair))
  yield* Effect.promise(() => Promise.all([list[0], list[1]]))
  yield* Effect.promise(() => Promise.race(list))
})
export const generic = <T extends Array<Promise<number>>>(items: T, either: T | typeof pair) =>
  Effect.tryPromise(() => Promise.all(items).then(() => Promise.all(either)))
export const own = Effect.gen(function* () {
  const Promise = { all: (promises: unknown) => promises }
  return Promise.all(list)
})
