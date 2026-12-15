// @strict: true
// @noEmit: true
// @filename: modules.d.ts
declare module "values" { export const both: boolean; }
declare module "index" { export { both } from "values"; }
// @filename: inheritedMemberOverOther.ts
import * as namespace from "index";
// The type parameters of an interface are in the table of its members. An
// inherited property replaces one with the same name.
interface Base<U> { T: U; }
interface Derived<T> extends Base<T[]> { own: T; }
interface Last<T, own> extends Derived<T> { last: own; }
declare const l: Last<string, boolean>;
const a: number = l.T;
const b: number = l.own;
const c: Last<string, boolean> = { last: true };
// The property of the first base is an alias, not a value: the second wins.
type Namespace = typeof namespace;
interface Other { both: number; }
interface Both<T> extends Namespace, Other { own: T; }
declare const both: Both<string>;
const d: string = both.both;
