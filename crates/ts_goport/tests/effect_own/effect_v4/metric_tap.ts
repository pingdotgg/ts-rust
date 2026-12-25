// rules: manualMetricTapToTrack
import { Effect, Metric, pipe } from "effect"
const size = Metric.gauge("size")
const failures = Metric.counter("failures")
declare const ask: Effect.Effect<number, string>
declare const pick: () => Metric.Gauge<number>
export const plain = ask.pipe(Effect.tap((n) => Metric.update(size, n)))
export const constant = ask.pipe(Effect.tapError(() => Metric.update(failures, 1)))
export const mapped = Effect.tapDefect(ask, function (defect) {
  return (Metric.update(failures, String(defect).length))
})
export const pattern = pipe(ask, Effect.map((n) => ({ n })), Effect.tap(({ n }) => Metric.update(size, n)))
export const direct = ask.pipe(Effect.tap(Metric.update(size, 1)))
// The metric or the function are needed each time, or there is more to do.
export const directError = ask.pipe(Effect.tapError(Metric.update(failures, 1) as never))
export const picked = ask.pipe(Effect.tap((n) => Metric.update(pick(), n)))
export const later = ask.pipe(Effect.tap((n) => Metric.update(last, n)))
export const own = ask.pipe(Effect.tap(function (n) {
  return Metric.update(size, n + arguments.length)
}))
export const named = ask.pipe(Effect.tap(function self(n) {
  return Metric.update(size, n + self.length)
}))
export const dataLast = ask.pipe(Effect.tap((n) => pipe(size, Metric.update(n))))
export const more = ask.pipe(Effect.tap((n) => Metric.update(size, n).pipe(Effect.andThen(Effect.void))))
export const map = ask.pipe(Effect.flatMap((n) => Metric.update(size, n)))
const last = Metric.gauge("last")
