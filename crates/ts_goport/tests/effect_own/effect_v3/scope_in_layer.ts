// rules: scopeInLayerEffect
import { Context, Effect, Layer, pipe, Scope } from "effect"
import { effect as make } from "effect/Layer"
class A extends Context.Tag("A")<A, number>() {}
const scoped = Effect.acquireRelease(Effect.succeed(1), () => Effect.void)
export const direct = Layer.effect(A, scoped)
export const curried = Layer.effect(A)(scoped)
export const piped = scoped.pipe(Layer.effect(A))
export const byPipe = pipe(scoped, Layer.effect(A))
export const named = make(A, scoped)
export const discard = Layer.effectDiscard(scoped)
export const inner = Layer.provide(Layer.effect(A, scoped), Layer.empty)
export const without = Layer.effect(A, Effect.succeed(1))
export const right = Layer.scoped(A, scoped)
const layer = Layer.effect(A, scoped)
export class Default extends Context.Tag("B")<Default, number>() {
  static Default = layer
}
export const inFunction = () => {
  class Outer extends Context.Tag("C")<Outer, number>() {
    static Default = layer
    static inner = class Inner extends Context.Tag("D")<Inner, number>() {
      static Default = layer
    }
  }
  return [Outer, Scope.make()]
}
