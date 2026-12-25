// rules: effectSleepZeroToYieldNow
import { Duration, Effect } from "effect"
export const all = [
  Effect.sleep(0), Effect.sleep("0 seconds"), Effect.sleep("0.0 seconds"), Effect.sleep("0 nanos"), Effect.sleep("0.0 nanos"),
  Effect.sleep("0.0 micros"), Effect.sleep(Duration.zero), Effect.sleep(Duration.micros(0n)), Effect.sleep([0, 0])
]
