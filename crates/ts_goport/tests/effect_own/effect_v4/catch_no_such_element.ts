// rules: mapSomeCatchNoSuchElement
import { Cause, Effect, Option, pipe } from "effect"
class Closed {
  readonly _tag = "Closed"
}
interface Fake {
  readonly _tag: "NoSuchElementError"
}
declare const first: Effect.Effect<number, Cause.NoSuchElementError | Closed>
declare const fake: Effect.Effect<number, Cause.NoSuchElementError | Fake>
declare const closed: Effect.Effect<number, Closed>
declare const untagged: Effect.Effect<number, Cause.NoSuchElementError | string>
export const byMap = first.pipe(
  Effect.map(Option.some),
  Effect.catchTag("NoSuchElementError", () => Effect.succeedNone),
)
export const byFunction = pipe(
  first,
  Effect.map((value) => pipe(value, Option.some)),
  Effect.catchTag("NoSuchElementError", (_error) => Effect.succeed(Option.none())),
  Effect.asVoid,
)
export const dataFirst = Effect.catchTag(Effect.asSome(first), "NoSuchElementError", function () {
  return pipe(Option.none(), Effect.succeed)
})
// The step in the middle, the handler, the types or the error are other ones.
export const between = first.pipe(
  Effect.asSome,
  Effect.tap(Effect.void),
  Effect.catchTag("NoSuchElementError", () => Effect.succeedNone),
)
export const otherTag = first.pipe(
  Effect.asSome,
  Effect.catchTag("Closed", () => Effect.succeedNone),
)
export const otherResult = first.pipe(
  Effect.asSome,
  Effect.catchTag("NoSuchElementError", () => Effect.succeedSome(0)),
)
export const pattern = first.pipe(
  Effect.asSome,
  Effect.catchTag("NoSuchElementError", ({}) => Effect.succeedNone),
)
export const typedMapper = first.pipe(
  Effect.map((value): Option.Option<number | string> => Option.some(value)),
  Effect.catchTag("NoSuchElementError", () => Effect.succeedNone),
)
export const typedHandler = first.pipe(
  Effect.asSome,
  Effect.catchTag("NoSuchElementError", (): Effect.Effect<Option.Option<string>> => Effect.succeedNone),
)
export const typeArguments = first.pipe(
  Effect.map(Option.some),
  Effect.catchTag("NoSuchElementError", () => Effect.succeed<Option.Option<string>>(Option.none())),
)
export const withFake = fake.pipe(
  Effect.asSome,
  Effect.catchTag("NoSuchElementError", () => Effect.succeedNone),
)
export const never = closed.pipe(
  Effect.asSome,
  Effect.catchTag("NoSuchElementError" as never, () => Effect.succeedNone),
)
export const noTag = untagged.pipe(
  Effect.asSome,
  Effect.catchTag("NoSuchElementError", () => Effect.succeedNone),
)
