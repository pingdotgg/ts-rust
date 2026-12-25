// rules: runEffectInsideEffect
import { NodeRuntime } from "@effect/platform-node"
import { runMain } from "@effect/platform-node/NodeRuntime"
import { Effect, pipe } from "effect"
const task = Effect.succeed(1)
export const gen = Effect.gen(function* () {
  yield* task
  Effect.runSync(task)
  Effect.runSyncExit(task)
  Effect.runPromiseExit(task, { uninterruptible: true })
  pipe(task, Effect.runPromise)
  task.pipe(Effect.runSyncExit)
  Effect.runSync(pipe(task, Effect.map((n) => Effect.runSync(Effect.succeed(n)))))
  const later = () => Effect.runPromiseExit(task)
  pipe(task, Effect.runFork, () => 1)
  runMain(task)
  Effect.runSync
  return later
})
export const outside = Effect.sync(() => {
  Effect.runSync(task)
  NodeRuntime.runMain(task)
  return () => task.pipe(runMain)
})
export const named = Effect.fn("named")(function* () {
  yield* task
  const run = Effect.runSyncExit
  return [run(task), [1].map(() => Effect.runSyncExit(task))]
}, Effect.tap(() => Effect.sync(() => runMain(task))))
export const plain = () => Effect.runSync(task)
runMain(task)
#### file node_modules/@effect/platform-node/package.json
{ "name": "@effect/platform-node", "version": "4.0.0", "types": "index.d.ts" }
#### file node_modules/@effect/platform-node/index.d.ts
export * as NodeRuntime from "./NodeRuntime.js"
#### file node_modules/@effect/platform-node/NodeRuntime.d.ts
import type { Effect } from "effect/Effect"
export declare const runMain: <A, E>(effect: Effect<A, E>) => void
