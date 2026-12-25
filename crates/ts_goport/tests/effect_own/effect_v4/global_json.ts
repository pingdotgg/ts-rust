// rules: globalJsonInEffect
import { Effect } from "effect"
export const read = (text: string) => JSON.parse(text)
export const both = Effect.gen(function* () {
  const value: unknown = JSON.parse("1")
  const parse = JSON.parse
  parse("2")
  JSON["stringify"](value)
  return () => JSON.stringify(value)
})
export const own = Effect.gen(function* () {
  const JSON = { parse: (text: string) => text }
  return JSON.parse("1")
})
