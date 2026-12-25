// rules: anyUnknownInErrorContext
import { Effect, Layer } from "effect"
declare const service: { readonly run: Effect.Effect<number, any>; readonly get: () => Effect.Effect<number, unknown> }
export const viaAccess = service.run
export const wrapped = (service.run)
export const checked = service.run satisfies Effect.Effect<unknown, unknown>
export const literal = { inner: service.run, viaAccess }
export const called = service.get().pipe(Effect.map((n) => n + 1))
export const other = Effect.catchCause(service.get(), () => Effect.fail<any>(1))
export const more = Effect.andThen(service.run, Effect.context<unknown>())
export const typed: Effect.Effect<number, any> = service.run
export const asAny = service.run as any
const base = <A>(make: () => A) => class { static make = make }
export class InExtends extends base(() => service.run) {}
export class InTypes extends base<Effect.Effect<void, any>>(() => Effect.void) {}
export class Field { inferred = service.run }
export interface InInterface { readonly run: Effect.Effect<number, any> }
export const layer = Layer.effectDiscard(service.get())
export const layers = Layer.mergeAll(layer, Layer.empty)
