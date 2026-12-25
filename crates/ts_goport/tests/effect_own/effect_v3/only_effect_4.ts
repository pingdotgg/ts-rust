// rules: mapSomeCatchNoSuchElement, manualMetricTapToTrack, timeoutCatchTagToTimeoutOrElse
import { Effect, Metric, Option } from "effect"
const size = Metric.gauge("size")
declare const ask: Effect.Effect<number>
declare const missing: Effect.Effect<number, { readonly _tag: "NoSuchElementError" }>
export const tap = ask.pipe(Effect.tap((n) => Metric.update(size, n)))
export const timeout = ask.pipe(
  Effect.timeout("1 second"),
  Effect.catchTag("TimeoutException", () => Effect.succeed(0)),
)
export const some = missing.pipe(
  Effect.map(Option.some),
  Effect.catchTag("NoSuchElementError", () => Effect.succeedNone),
)
