// rules: flatMapProvideServiceToProvideServiceEffect
import { Context, Effect } from "effect"
class Store extends Context.Tag("Store")<Store, { readonly get: string }>() {}
declare const program: Effect.Effect<string, "lost", Store>
declare const open: Effect.Effect<{ readonly get: string }, "closed">
export const a = open.pipe(Effect.flatMap((store) => Effect.provideService(program, Store, store)))
export const b = open.pipe(Effect.andThen((store) => program.pipe(Effect.provideService(Store, store))))
export const c = open.pipe(Effect.flatMap((store) => Effect.provideService(program, Store, { get: store.get })))
