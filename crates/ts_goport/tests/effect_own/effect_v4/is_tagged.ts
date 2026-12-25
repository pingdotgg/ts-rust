// rules: catchAllTagDispatchToCatchTag, catchIfTagToCatchTag, catchConditionalRefailToCatchIf
import { Data, Effect, Predicate } from "effect"
class A extends Data.TaggedError("A")<{}> {}
class B extends Data.TaggedError("B")<{}> {}
declare const failable: Effect.Effect<number, A | B>
export const data = failable.pipe(
  Effect.catch((error) => Predicate.isTagged(error, "A") ? Effect.succeed(1) : Effect.fail(error)),
)
export const curried = failable.pipe(Effect.catchIf((error) => Predicate.isTagged("A")(error), () => Effect.succeed(1)))
export const defaultFirst = failable.pipe(Effect.catch((error) => {
  switch (error._tag) {
    default:
      return Effect.fail(error)
    case "B":
      return Effect.succeed(2)
  }
}))
export const optional = failable.pipe(
  Effect.catch((error) => Predicate?.isTagged(error, "A") ? Effect.succeed(1) : Effect.fail(error)),
)
