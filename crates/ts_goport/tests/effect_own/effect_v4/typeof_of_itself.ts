// rules: unnecessaryTypeofType
import { Schema } from "effect"
const Entity = Schema.Struct({ name: Schema.String })
export interface Entity extends Schema.Schema.Type<typeof Entity> {}
const Direct = Schema.Struct({ name: Schema.String })
export interface Direct extends Pick<typeof Direct.Type, "name"> {}
const Member = Schema.Struct({ name: Schema.String })
export interface Member extends Pick<typeof Member.Type, "name"> {
  readonly nested?: typeof Member.Type
}
const Alias = Schema.Struct({ name: Schema.String })
export type Alias = typeof Alias.Type
export interface Other extends Pick<typeof Alias.Type, "name"> {}
