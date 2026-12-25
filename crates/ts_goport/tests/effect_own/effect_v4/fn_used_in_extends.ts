// rules: effectFnOpportunity
import { Effect } from "effect"
const base = <A>(make: A) => class { static make = make }
export class Early extends base(usedInExtends) {}
export class OnlyType extends base<typeof usedInType | undefined>(undefined) {}
export interface AlsoType { readonly run: typeof usedInType }
function usedInExtends(n: number) {
  return Effect.gen(function* () {
    return yield* Effect.succeed(n)
  }).pipe(Effect.withSpan("extends"))
}
function usedInType(n: number) {
  return Effect.gen(function* () {
    return yield* Effect.succeed(n)
  }).pipe(Effect.withSpan("type"))
}
export class Late extends base(usedInType) {}
