// rules: matchEffectToMatch
import { Effect } from "effect"
declare const effect: Effect.Effect<number, string>
declare const more: { onFailure: () => Effect.Effect<number> }
const handlers = { onFailure: () => Effect.succeed(0), onSuccess: (n: number) => Effect.succeed(n) } as const
export const a = Effect.matchEffect(effect, {
  onFailure: () => Effect.succeed(0),
  onSuccess: (n) => Effect.succeed(n),
} as const)
export const b = Effect.matchEffect(effect, {
  onSuccess: (n: number) => Effect.succeed(n),
  onFailure: () => Effect.succeed(0),
  ...more,
})
export const c = Effect.matchEffect(effect, {
  ["onSuccess"]: (n: number) => Effect.succeed(n),
  onFailure: () => Effect.succeed(0),
})
export const d = Effect.matchEffect(effect, handlers)
