// rules: cryptoRandomUUID, cryptoRandomUUIDInEffect, nodeBuiltinImport
import { Effect } from "effect"
import * as nodeCrypto from "node:crypto"
export const id = crypto.randomUUID()
export const inside = Effect.sync(() => crypto.randomUUID())
export const hash = nodeCrypto.createHash("md5")
