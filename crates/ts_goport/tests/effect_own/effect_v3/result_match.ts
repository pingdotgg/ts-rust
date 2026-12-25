// rules: resultMatchToFromResult, matchBooleanToIsSuccess
import { Effect, Either } from "effect"
declare const port: Either.Either<number, string>
export const a = Either.match(port, { onLeft: Effect.fail, onRight: Effect.succeed })
export const b = Effect.match(Effect.fromNullable(port), { onFailure: () => true, onSuccess: () => false })
