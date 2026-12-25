// rules: effectSleepZeroToYieldNow
import { Duration, Effect, pipe } from "effect"
import * as All from "effect"
import * as Dur from "effect/Duration"
import { millis, zero } from "effect/Duration"
import { sleep } from "effect/Effect"
const Alias = Duration
const none = 0
export const yes = [
  Effect.sleep(0), Effect.sleep(-0), Effect.sleep(+0), Effect.sleep(0.0), Effect.sleep(0x0), Effect.sleep(0n), Effect.sleep(-0n),
  sleep("0 seconds"), sleep(`0 millis`), sleep("-0.00  \t days"), sleep("0.0 nanos"), sleep([0, 0]), sleep([-0, (0)]),
  sleep(Duration.zero), sleep(Dur.zero), sleep(All.Duration.zero), sleep(Duration.millis(0)), sleep(Duration.nanos(0n)),
  sleep(Dur.weeks(-0)), sleep((Duration as typeof Duration).hours((0 as number))), sleep(0 satisfies number),
  (Effect.sleep as typeof Effect.sleep)(0), (0, Effect).sleep(0)
]
export const no = [
  Effect.sleep(1), Effect.sleep("1 seconds"), sleep([0, 1]), sleep(none), sleep(zero), sleep(millis(0)), sleep(Alias.zero),
  sleep(Duration.millis(1)), sleep(Duration.nanos(1n)), sleep(Duration.fromInputUnsafe(0)), pipe(0, Effect.sleep),
  Effect?.sleep(0), Effect.sleep(Duration?.zero), sleep(0!), sleep(Duration["zero"]), sleep(0 || 0), sleep(~0 as 0), Effect.delay(yes[0]!, 0)
]
