// rules: timeoutCatchTagToTimeoutOrElse
import { Effect, Option, pipe } from "effect"
class Closed {
  readonly _tag = "Closed"
}
declare const ask: Effect.Effect<string, Closed>
declare const slow: Effect.Effect<string, { readonly _tag: "Closed" | "TimeoutError" }>
declare const unknown: Effect.Effect<string, unknown>
export const orElse = ask.pipe(
  Effect.timeout("5 seconds"),
  Effect.catchTag("TimeoutError", (_error) => Effect.succeed("late")),
)
export const typeArguments = Effect.timeout<string, Closed, never>(ask, 500).pipe(
  Effect.catchTag("TimeoutError", () => Effect.succeed("late")),
)
export const option = pipe(
  ask,
  Effect.timeout(500),
  Effect.map(Option.some),
  Effect.catchTag("TimeoutError", () => Effect.succeedNone),
)
// The error is used, it can come from before, or the handler is another one.
export const used = ask.pipe(
  Effect.timeout(500),
  Effect.catchTag("TimeoutError", (error) => Effect.succeed(error.message)),
)
export const before = slow.pipe(
  Effect.timeout(500),
  Effect.catchTag("TimeoutError", () => Effect.succeed("late")),
)
export const beforeUnknown = unknown.pipe(
  Effect.timeout(500),
  Effect.catchTag("TimeoutError" as never, () => Effect.succeed("late")),
)
export const otherOption = ask.pipe(
  Effect.timeout(500),
  Effect.asSome,
  Effect.catchTag("TimeoutError", () => Effect.succeedSome("late")),
)
export const ownFunction = ask.pipe(
  Effect.timeout(500),
  Effect.catchTag("TimeoutError", function () {
    return Effect.succeed("late")
  }),
)
export const otherTag = ask.pipe(
  Effect.timeout(500),
  Effect.catchTag("Closed", () => Effect.succeed("closed")),
)
