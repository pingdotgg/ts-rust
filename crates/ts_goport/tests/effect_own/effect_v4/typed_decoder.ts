// rules: preferTypedSchemaDecoder
import { pipe, Schema, SchemaParser } from "effect"
const Person = Schema.Struct({ age: Schema.NumberFromString })
const { decodeUnknownSync } = Schema
declare const known: { readonly age: string }
declare const unknown: unknown
declare const any: any
const decode = Schema.decodeUnknownSync(Person)
export const a = Schema.decodeUnknownSync(Person)(known)
export const b = Schema.decodeUnknownSync(Person)({ age: "1" })
export const c = Schema.decodeUnknownSync(Person)({ age: 1 })
export const d = Schema.decodeUnknownSync(Person)(unknown)
export const e = Schema.decodeUnknownSync(Person)(any)
export const f = pipe(known, Schema.decodeUnknownEffect(Person))
export const g = pipe(known, (x) => x, Schema.decodeUnknownOption(Person))
export const h = Schema.decodeUnknownSync(Person)(known, { errors: "all" })
export const i = Schema.decodeUnknownSync(Person, { errors: "all" })(known)
export const j = decodeUnknownSync(Person)(known)
export const k = SchemaParser.decodeUnknownResult(Person)(known)
export const l = decode(known)
export const m = [known].map(Schema.decodeUnknownExit(Person))
export const n = <T extends { readonly age: string }>(value: T) => Schema.decodeUnknownSync(Person)(value)
export const o = Schema.decodeSync(Person)(known)
export const p = pipe(known, Schema.decodeUnknownSync(Person), Schema.encodeSync(Person), Schema.decodeUnknownPromise(Person))
export const q = Schema.decodeUnknownSync(Schema.Array(Schema.String))((["a"]))
