// rules: flatMapToTap, flatMapMapToZipWith, flatMapIdentityToFlatten, mapConstToAs, onExitFailureToOnError
import { Effect, Exit } from "effect"
declare const find: Effect.Effect<string>
declare const audit: (name: string) => Effect.Effect<number>
export const a = find.pipe(Effect.flatMap((name) => audit(name).pipe(Effect.as(name))))
export const b = find.pipe(Effect.andThen((name) => audit(name).pipe(Effect.as(name))))
export const c = find.pipe(Effect.flatMap((name) => audit("a").pipe(Effect.map((id) => name + id))))
export const d = Effect.succeed(find).pipe(Effect.flatMap((effect) => effect), Effect.map(() => 1))
export const e = find.pipe(Effect.onExit((exit) => Exit.isFailure(exit) ? audit("b") : Effect.void))
