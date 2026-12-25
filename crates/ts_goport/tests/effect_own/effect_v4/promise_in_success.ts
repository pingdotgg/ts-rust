// rules: promiseInEffectSuccess
import { Effect } from "effect"
declare const load: (id: number) => Promise<string>
export const lost = Effect.succeed(load(1))
export const wrapped = (Effect.succeed(load(1)))
export const checked = Effect.succeed(load(1)) satisfies Effect.Effect<unknown>
declare const service: { readonly run: Effect.Effect<Promise<number>> }
export const viaAccess = service.run
export const literal = { inner: service.run, viaAccess }
const base = <A>(make: () => A) => class { static make = make }
export class InExtends extends base(() => Effect.succeed(load(2))) {}
export class InTypes extends base<Effect.Effect<Promise<number>>>(() => service.run) {}
export const asked: Effect.Effect<Promise<number>> = service.run
