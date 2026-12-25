// rules: preferSchemaTypeProperty
import { Schema } from "effect"
const User = Schema.Struct({ name: Schema.String })
export type A = Schema.Schema.Encoded<typeof User>
export type B = Schema.Schema.Context<typeof User>
