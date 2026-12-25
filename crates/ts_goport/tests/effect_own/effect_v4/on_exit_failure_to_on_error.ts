// rules: onExitFailureToOnError
import { Effect, Exit, Predicate, pipe } from "effect"
declare const run: Effect.Effect<number, string>
declare const other: Exit.Exit<number, string>
const log = Effect.log("failed")
export const a = run.pipe(Effect.onExit((exit) => (Exit.isFailure(exit) ? Effect.logError(exit.cause) : Effect.void)))
export const b = Effect.onExit(run, function (exit) { if (exit._tag === "Failure") { return log } return Effect.void })
export const c = Effect.onExit(run, (exit) => { if ("Success" === exit._tag) return (Effect.void); else return log })
export const d = Effect.onExit(run, (exit) => { switch (exit._tag) { default: return Effect.void; case "Failure": return log } })
export const e = Effect.onExit(run, (exit) => !exit.pipe(Exit.isSuccess) ? log : Effect.void)
export const f = Effect.onExit(run, (exit) => pipe(exit, Exit.isFailure) === false ? Effect.void : log)
export const g = Effect.onExit(run, <A, E>(exit: Exit.Exit<A, E>) => (Exit.isSuccess(exit) as boolean) === true ? Effect.void : log)
// It does something for a success too.
export const h = Effect.onExit(run, (exit) => Exit.isFailure(exit) ? log : Effect.log("done"))
export const i = Effect.onExit(run, (exit) => Exit.isSuccess(exit) ? log : Effect.void)
export const j = Effect.onExit(run, (exit) => { if (Exit.isFailure(exit)) return log; if (Exit.isSuccess(exit)) return Effect.void; return log })
// Another test.
export const k = Effect.onExit(run, (exit) => exit._tag !== "Failure" ? Effect.void : log)
export const l = Effect.onExit(run, (exit) => exit._tag == "Failure" ? log : Effect.void)
export const m = Effect.onExit(run, (exit) => Exit.hasInterrupts(exit) ? log : Effect.void)
export const n = Effect.onExit(run, (exit) => Predicate.isTagged(exit, "Failure") ? log : Effect.void)
export const o = Effect.onExit(run, (exit) => Exit.isFailure(exit) ? Effect.sync(() => { exit = other }) : Effect.void)
export const p = Effect.onExit(run, ({ _tag }) => _tag === "Failure" ? log : Effect.void)
export const q = Effect.onExit(run, Exit.match({ onFailure: () => log, onSuccess: () => Effect.void }))
