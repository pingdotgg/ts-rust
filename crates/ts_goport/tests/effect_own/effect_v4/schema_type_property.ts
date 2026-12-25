// rules: preferSchemaTypeProperty
import { Schema, Schema as S } from "effect"
const User = Schema.Struct({ name: Schema.String })
export type A = Schema.Schema.Type<typeof User>
export type B = S.Codec.Encoded<typeof User>
export type C = Array<Schema.Codec.DecodingServices<typeof User>>
export type D = typeof User.Type
export interface E extends Schema.Schema.Type<typeof User> {}
export type F = Schema.Codec.Encoded<Schema.Schema<string>>
