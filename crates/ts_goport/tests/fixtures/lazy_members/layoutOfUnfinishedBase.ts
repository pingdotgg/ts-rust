// @strict: true
// @noEmit: true
// The base of Circle picks a property of a Circle. So a layout of Circle is made
// for the same base types while the properties of the base are not there.
type Picked<A> = Pick<Circle<A>, "a">;
interface Circle<A> extends Picked<1> { b: A; }
declare const circle: Circle<string>;
const picked: number = circle.a;
interface Other<A> extends Circle<A> { c: A; }
declare const other: Other<string>;
const inherited: number = other.a;

interface Direct<A> extends Pick<Direct<1>, "a"> { }
declare const direct: Direct<string>;
const missing: number = direct.a;
