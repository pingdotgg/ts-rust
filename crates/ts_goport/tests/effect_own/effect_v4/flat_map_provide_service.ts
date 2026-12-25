// rules: flatMapProvideServiceToProvideServiceEffect
import { Context, Effect, pipe } from "effect"
interface Shape { readonly get: Effect.Effect<string> }
class Store extends Context.Service<Store, Shape>()("Store") {}
class Other extends Context.Service<Other, { readonly id: number }>()("Other") {}
const Port = Context.Service<"Port", number>("Port")
declare const listen: Effect.Effect<void, never, "Port">
declare const program: Effect.Effect<string, "lost", Store | Other>
declare const open: Effect.Effect<Shape, "closed", Other>
export const a = open.pipe(Effect.flatMap((store) => Effect.provideService(program, Store, store)))
export const b = Effect.andThen(open, (store) => { return program.pipe(Effect.asVoid, Effect.provideService(Store, (store))) })
export const c = pipe(open, Effect.flatMap(function (store) { return pipe(program, Effect.provideService(Store, store)) }))
export const d = Effect.succeed(80).pipe(Effect.flatMap((port) => Effect.provideService(listen, Port, port)))
declare const either: Effect.Effect<Shape, 1> | Effect.Effect<Shape & { readonly more: 1 }, 2>
export const e = Effect.flatMap(either, (store) => Effect.provideService(program, Store, store))
// The parameter is not only the service.
export const f = open.pipe(Effect.flatMap((store) => Effect.provideService(store.get, Store, store)))
export const g = open.pipe(Effect.flatMap((store) => Effect.provideService(program, Store, { ...store })))
export const h = open.pipe(Effect.flatMap((store) => Effect.provideService(program, Other, { id: 1 })))
export const i = open.pipe(Effect.flatMap(({ get }) => Effect.provideService(program, Store, { get })))
export const j = open.pipe(Effect.flatMap(function self(store) { return Effect.provideService(Effect.as(program, self), Store, store) }))
// The types are other ones.
export const k = open.pipe(Effect.flatMap((store) => Effect.provideService<Store, Shape>(Store, store)(program)))
export const l = open.pipe(Effect.flatMap((store): Effect.Effect<string, unknown, Store | Other> => Effect.provideService(program, Store, store)))
declare const any: Effect.Effect<any, never, Other>
export const m = any.pipe(Effect.flatMap((store) => Effect.provideService(program, Store, store)))
export const n = open.pipe(Effect.flatMap((store) => Effect.provideService(program, Store, store).pipe(Effect.asVoid)))
