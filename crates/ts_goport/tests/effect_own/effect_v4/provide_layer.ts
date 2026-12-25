// rules: provideLayerSucceedToProvideService
import { Context, Effect, Layer, pipe } from "effect"
interface Shape { readonly n: number }
class A extends Context.Service<A, Shape>()("A") {}
const B = Context.Service<Shape>("B")
const need = Effect.all([A, B])
const use = Effect.service(A)
export const a = use.pipe(Effect.provide(Layer.succeed(A)({ n: 1 })))
export const b = Effect.provide(use, Layer.succeed(A)({ n: 1 }))
export const c = pipe(use, Effect.provide(Layer.succeed(A, { n: 1 })))
export const d = pipe(use, Effect.provide(Layer.effect(A)(Effect.succeed({ n: 1 }))))
export const e = pipe(use, Effect.provide(Layer.succeed(A)<Shape>({ n: 1 } as never)))
export const f = pipe(use, Effect.provide(((Layer.succeed(A)({ n: 1 })))))
export const g = pipe(need, Effect.provide([Layer.succeed(A)({ n: 1 }), Layer.succeed(B)({ n: 1 })]))
const layer = Layer.succeed(A)({ n: 1 })
export const h = pipe(use, Effect.provide(layer))
export const i = pipe(use, Effect.provide(Layer.succeed(A)({ n: 1 }), { local: true }))
export const j = pipe(use, Effect.provide(pipe({ n: 1 }, Layer.succeed(A))))
export const k = pipe(use, Effect.provide(Layer.effect<A, Shape>(A)(Effect.succeed({ n: 1 }))))
export const l = pipe(use, Effect.provide(Layer.sync(A)(() => ({ n: 1 }))))
